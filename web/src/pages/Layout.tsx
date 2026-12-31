import { AppShell } from "@astryxdesign/core/AppShell";
import { SideNav, SideNavHeading, SideNavItem, SideNavSection } from "@astryxdesign/core/SideNav";
import { MediaTheme } from "@astryxdesign/core/theme";
import { useQueryClient } from "@tanstack/react-query";
import {
  BookOpen,
  Bot,
  CalendarClock,
  CircleHelp,
  FolderClosed,
  History,
  KeyRound,
  Mail,
  Plug,
  Plus,
  Sparkles,
  SquareTerminal,
  UserRound,
  Users,
} from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { Outlet, useLocation, useNavigate } from "react-router";
import { api, errorText } from "../api";
import { BRAND } from "../brand";
import { setMe, useAi, useFolders, useUser } from "../session";
import { clearResult, lastResult, useSso } from "../sso";
import type { SsoChoice, User } from "../types";
import { Button, Dialog, ErrorNote, Field, IconButton, Logo } from "../ui";
import { notify } from "../ui/announce";
import { BrandIcon } from "../ui/BrandIcon";
import { NameDialog } from "./Library";

/** The frame around every page except the designer. */
export function Layout() {
  const user = useUser();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const [asking, setAsking] = useState<"account" | "password" | "folder" | SsoChoice | null>(null);
  const sso = useSso();
  const ai = useAi();
  useEffect(() => {
    const result = lastResult();
    if (result) notify(result.text, result.error);
    clearResult();
  }, []);
  // Whether there is more to see than the password.
  const accounts = sso.length > 0 || user.linked;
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
        header={<SideNavHeading heading={BRAND} headingHref="/" icon={<Logo size={24} />} />}
        footer={
          <div className="rail-footer">
            <Button
              kind="quiet"
              onClick={() => setAsking(accounts ? "account" : "password")}
              hint={accounts ? "Your account" : "Change your password"}
            >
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
          {ai.data?.mcp && page("/ai-tools", "AI tools", Bot)}
          {page("/api-keys", "API keys", SquareTerminal)}
        </SideNavSection>
        {admin && (
          <SideNavSection title="Manage">
            {page("/admin/connections", "Connections", Plug)}
            {page("/admin/users", "People", UserRound)}
            {page("/admin/groups", "Groups", Users)}
            {page("/admin/sign-in", "Sign-in", KeyRound)}
            {page("/admin/email", "Email", Mail)}
            {page("/admin/ai", "AI", Sparkles)}
            {page("/admin/setup", "Setup guide", BookOpen)}
          </SideNavSection>
        )}
        <SideNavSection title="Support">{page("/help", "Help", CircleHelp)}</SideNavSection>
      </SideNav>
    </MediaTheme>
  );
  return (
    <AppShell sideNav={nav} variant="section">
      <Outlet />
      {asking === "account" && (
        <AccountDialog user={user} sso={sso} onChoose={setAsking} onClose={() => setAsking(null)} />
      )}
      {typeof asking === "object" && asking && (
        <ConnectDialog choice={asking} onClose={() => setAsking(null)} username={user.username} />
      )}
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

/** The ways someone can sign in. */
function AccountDialog({
  user,
  sso,
  onChoose,
  onClose,
}: {
  user: User;
  sso: SsoChoice[];
  onChoose: (next: "password" | SsoChoice) => void;
  onClose: () => void;
}) {
  return (
    <Dialog
      title="Your account"
      size="small"
      onClose={onClose}
      onSubmit={onClose}
      footer={
        <Button type="submit" kind="primary">
          Done
        </Button>
      }
    >
      <p>
        You are signed in as <strong>{user.username}</strong>.
      </p>
      <div className="ways">
        <div>
          <span>Password</span>
          {user.has_password ? (
            <Button onClick={() => onChoose("password")} label="Change your password">
              Change
            </Button>
          ) : (
            <span className="hint">Not used</span>
          )}
        </div>
        {user.linked && (
          <div>
            <span>Single sign-on</span>
            <span className="hint">Connected</span>
          </div>
        )}
        {/* An account can have one identity. */}
        {!user.linked &&
          user.has_password &&
          sso.map((choice) => (
            <div key={choice.provider}>
              <span className="row">
                <BrandIcon provider={choice.provider} /> {choice.name}
              </span>
              <Button onClick={() => onChoose(choice)} label={`Connect ${choice.name}`}>
                Connect
              </Button>
            </div>
          ))}
      </div>
    </Dialog>
  );
}

function ConnectDialog({ choice, onClose, username }: { choice: SsoChoice; onClose: () => void; username: string }) {
  const [password, setPassword] = useState("");
  const [error, setError] = useState<unknown>(null);
  const connect = async () => {
    try {
      location.assign(await api.post<string>("/sso/link", { provider: choice.provider, password }));
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title={`Connect ${choice.name}`}
      size="small"
      onClose={onClose}
      onSubmit={() => void connect()}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary">
            Continue
          </Button>
        </>
      }
    >
      <p>You sign in there once, and can then use it to open this account.</p>
      <input type="text" hidden readOnly autoComplete="username" value={username} />
      <Field label="Current password" hint="To make sure that it is you">
        {(ids) => (
          <input
            {...ids}
            type="password"
            autoComplete="current-password"
            required
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        )}
      </Field>
      <ErrorNote error={error} />
    </Dialog>
  );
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
