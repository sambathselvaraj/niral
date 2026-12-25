import { AppShell } from "@astryxdesign/core/AppShell";
import { SideNav, SideNavHeading, SideNavItem, SideNavSection } from "@astryxdesign/core/SideNav";
import { MediaTheme } from "@astryxdesign/core/theme";
import { useQueryClient } from "@tanstack/react-query";
import { CalendarClock, FolderClosed, History, Plug, Plus, Users } from "lucide-react";
import { type ReactNode, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router";
import { api, errorText } from "../api";
import { BRAND } from "../brand";
import { setMe, useFolders, useUser } from "../session";
import { Button, Dialog, ErrorNote, Field, IconButton, Registration } from "../ui";
import { notify } from "../ui/announce";
import { NameDialog } from "./Library";

/** The frame around every page except the designer. */
export function Layout() {
  const user = useUser();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const [asking, setAsking] = useState<"password" | "folder" | null>(null);
  const admin = user.role === "admin";
  const signOut = async () => {
    try {
      await api.delete("/session");
      setMe(queries, null);
      await navigate("/");
    } catch (e) {
      notify(errorText(e), true);
    }
  };
  const page = (href: string, label: string, Icon: typeof History) => (
    <SideNavItem label={label} href={href} icon={<Icon size={16} aria-hidden />} isSelected={pathname === href} />
  );
  const nav = (
    <MediaTheme mode="dark">
      <SideNav
        header={<SideNavHeading heading={BRAND} headingHref="/" icon={<Registration size={24} />} />}
        footer={
          <div className="rail-footer">
            <Button kind="quiet" onClick={() => setAsking("password")} hint="Change your password">
              {user.display_name}
            </Button>
            <Button kind="quiet" onClick={() => void signOut()}>
              Sign out
            </Button>
          </div>
        }
      >
        <SideNavSection
          title="Folders"
          endContent={
            admin && (
              <IconButton label="New folder" small onClick={() => setAsking("folder")}>
                <Plus size={14} aria-hidden />
              </IconButton>
            )
          }
        >
          <Folders />
        </SideNavSection>
        <SideNavSection title="Activity">
          {page("/runs", "My runs", History)}
          {user.role !== "viewer" && page("/schedules", "Schedules", CalendarClock)}
        </SideNavSection>
        {admin && (
          <SideNavSection title="Manage">
            {page("/admin/connections", "Connections", Plug)}
            {page("/admin/users", "People", Users)}
          </SideNavSection>
        )}
      </SideNav>
    </MediaTheme>
  );
  return (
    <AppShell sideNav={nav} variant="section">
      <Outlet />
      {asking === "password" && <PasswordDialog onClose={() => setAsking(null)} username={user.username} />}
      {asking === "folder" && (
        <NameDialog
          title="New folder"
          action="Create folder"
          onClose={() => setAsking(null)}
          onDone={async (name) => {
            const made = await api.post<string>("/folders", { parent_id: null, name });
            void queries.invalidateQueries({ queryKey: ["folders"] });
            await navigate(`/folders/${made}`);
          }}
        />
      )}
    </AppShell>
  );
}

function Folders() {
  const { data = [], isSuccess } = useFolders();
  const { pathname } = useLocation();
  // The start page shows the first folder.
  const current = pathname === "/" ? data[0]?.id : pathname.match(/^\/folders\/([^/]+)/)?.[1];
  // A folder whose parent the person cannot see stands on its own.
  const known = new Set(data.map((f) => f.id));
  const level = (parent: string | null): ReactNode =>
    data
      .filter((f) => (f.parent_id && known.has(f.parent_id) ? f.parent_id : null) === parent)
      .map((f) => {
        const inside = data.some((o) => o.parent_id === f.id);
        return (
          <SideNavItem
            key={f.id}
            label={f.name}
            href={`/folders/${f.id}`}
            icon={<FolderClosed size={16} aria-hidden />}
            isSelected={f.id === current}
            {...(inside ? { collapsible: false, children: level(f.id) } : {})}
          />
        );
      });
  if (isSuccess && data.length === 0) return <p className="rail-note">None yet</p>;
  return level(null);
}

function PasswordDialog({ onClose, username }: { onClose: () => void; username: string }) {
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [error, setError] = useState<unknown>(null);
  const change = async () => {
    try {
      await api.put("/me/password", { current, new: next });
      notify("Your password was changed.");
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title="Change your password"
      size="small"
      onClose={onClose}
      onSubmit={() => void change()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary">
            Change password
          </Button>
        </>
      }
    >
      <input type="text" hidden readOnly autoComplete="username" value={username} />
      <Field label="Current password">
        {(ids) => (
          <input
            {...ids}
            type="password"
            autoComplete="current-password"
            required
            value={current}
            onChange={(e) => setCurrent(e.target.value)}
          />
        )}
      </Field>
      <Field label="New password" hint="At least 10 characters">
        {(ids) => (
          <input
            {...ids}
            type="password"
            autoComplete="new-password"
            required
            minLength={10}
            value={next}
            onChange={(e) => setNext(e.target.value)}
          />
        )}
      </Field>
      <ErrorNote error={error} />
    </Dialog>
  );
}
