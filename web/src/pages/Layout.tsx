import { useQueryClient } from "@tanstack/react-query";
import { FileChartColumn } from "lucide-react";
import { useState } from "react";
import { NavLink, Outlet, useNavigate } from "react-router";
import { api, errorText } from "../api";
import { setMe, useUser } from "../session";
import { Button, Dialog, ErrorNote, Field } from "../ui";
import { notify } from "../ui/announce";

/** The frame around every page except the designer. */
export function Layout() {
  const user = useUser();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const [changing, setChanging] = useState(false);
  const signOut = async () => {
    try {
      await api.delete("/session");
      setMe(queries, null);
      await navigate("/");
    } catch (e) {
      notify(errorText(e), true);
    }
  };
  return (
    <>
      <header className="top-bar">
        <NavLink to="/" className="brand" aria-label="Reporter, all reports">
          <FileChartColumn size={20} aria-hidden /> Reporter
        </NavLink>
        <nav aria-label="Main">
          <NavLink to="/">Reports</NavLink>
          <NavLink to="/runs">My runs</NavLink>
          {user.role === "admin" && (
            <>
              <NavLink to="/admin/connections">Connections</NavLink>
              <NavLink to="/admin/users">People</NavLink>
            </>
          )}
        </nav>
        <Button kind="quiet" onClick={() => setChanging(true)} title="Change your password">
          {user.display_name}
        </Button>
        <Button kind="quiet" onClick={() => void signOut()}>
          Sign out
        </Button>
      </header>
      <Outlet />
      {changing && <PasswordDialog onClose={() => setChanging(false)} username={user.username} />}
    </>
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
