import { useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarClock, FileInput, FolderPlus, Pencil, Plus, Share2, Trash2, Upload } from "lucide-react";
import { lazy, type ReactNode, Suspense, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { api, errorText } from "../api";
import { canWriteCode, shortDate, useFolders, useUser } from "../session";
import type { Contents, Folder, Grant, Imported, User } from "../types";
import {
  Button,
  ConfirmDialog,
  Dialog,
  Empty,
  ErrorNote,
  IconButton,
  List,
  ListRow,
  Select,
  Tag,
  TextField,
  useTitle,
} from "../ui";
import { notify } from "../ui/announce";
import { ScheduleDialog, useMail } from "./ScheduleDialog";

// Brings the code editor, which the rest of the page does without.
const SharedDatasetDialog = lazy(() =>
  import("./SharedDatasetDialog").then((m) => ({ default: m.SharedDatasetDialog })),
);

// Knows the designer, which is large.
const ImportDialog = lazy(() => import("./ImportDialog").then((m) => ({ default: m.ImportDialog })));

type Asking =
  | { what: "new-folder"; parent: string | null }
  | { what: "rename-folder" }
  | { what: "share" }
  | { what: "dataset"; id: string | null }
  | { what: "schedule"; report: { id: string; name: string } }
  | { what: "import"; imported: Imported }
  | { what: "delete"; path: string; name: string; leave?: boolean };

export function Library() {
  const { id } = useParams();
  const user = useUser();
  const folders = useFolders();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const [asking, setAsking] = useState<Asking | null>(null);
  const mail = useMail();
  const upload = useRef<HTMLInputElement>(null);
  const rdl = useRef<HTMLInputElement>(null);
  const list = folders.data ?? [];
  const folder = id ? list.find((f) => f.id === id) : list[0];
  const contents = useQuery({
    queryKey: ["folder", folder?.id],
    enabled: folder !== undefined,
    queryFn: () => api.get<Contents>(`/folders/${folder?.id}`),
  });
  useTitle(folder?.name ?? "Reports");
  const refresh = () => {
    void queries.invalidateQueries({ queryKey: ["folder"] });
    void queries.invalidateQueries({ queryKey: ["folders"] });
  };
  const close = () => setAsking(null);
  const admin = user.role === "admin";
  const edit = folder?.can_edit ?? false;
  const { reports = [], files = [], datasets = [] } = contents.data ?? {};

  const sendFile = async (file: File) => {
    try {
      await api.upload(folder?.id ?? "", file);
      refresh();
      notify(`${file.name} was uploaded.`);
    } catch (e) {
      notify(errorText(e), true);
    }
  };
  const convert = async (file: File) => {
    try {
      setAsking({ what: "import", imported: await api.convert(file) });
    } catch (e) {
      notify(errorText(e), true);
    }
  };
  const remove = (path: string, name: string) => (
    <IconButton label={`Delete ${name}`} onClick={() => setAsking({ what: "delete", path, name })}>
      <Trash2 size={16} aria-hidden />
    </IconButton>
  );

  return (
    <div className="page">
      <ErrorNote error={folders.error ?? contents.error} />
      {folders.isSuccess && !folder && (
        <Empty title={id ? "This folder does not exist" : "No reports yet"}>
          <p>{admin ? "Create a folder to keep reports in." : "Ask an administrator for access to a folder."}</p>
        </Empty>
      )}
      {folder && (
        <>
          <div className="page-head">
            <h1>{folder.name}</h1>
            <div className="row wrap">
              {edit && (
                <Button kind="primary" href={`/design/new?folder=${folder.id}`} icon={<Plus size={14} aria-hidden />}>
                  New report
                </Button>
              )}
              {edit && (
                <>
                  <Button onClick={() => setAsking({ what: "dataset", id: null })}>New shared dataset</Button>
                  <Button onClick={() => upload.current?.click()} icon={<Upload size={14} aria-hidden />}>
                    Upload a file
                  </Button>
                  {canWriteCode(user) && (
                    <Button onClick={() => rdl.current?.click()} icon={<FileInput size={14} aria-hidden />}>
                      Import from SSRS
                    </Button>
                  )}
                  <IconButton
                    label={`New folder inside ${folder.name}`}
                    onClick={() => setAsking({ what: "new-folder", parent: folder.id })}
                  >
                    <FolderPlus size={16} aria-hidden />
                  </IconButton>
                </>
              )}
              {admin && (
                <>
                  <IconButton label="Who can see this folder" onClick={() => setAsking({ what: "share" })}>
                    <Share2 size={16} aria-hidden />
                  </IconButton>
                  <IconButton label="Rename the folder" onClick={() => setAsking({ what: "rename-folder" })}>
                    <Pencil size={16} aria-hidden />
                  </IconButton>
                  <IconButton
                    label="Delete the folder"
                    onClick={() =>
                      setAsking({ what: "delete", path: `/folders/${folder.id}`, name: folder.name, leave: true })
                    }
                  >
                    <Trash2 size={16} aria-hidden />
                  </IconButton>
                </>
              )}
            </div>
          </div>
          {contents.isSuccess && reports.length === 0 && (
            <Empty title="No reports in this folder">
              {edit && <p>Start with a new report, or upload the file it will show.</p>}
            </Empty>
          )}
          {reports.length > 0 && (
            <List title="Reports" heads={["Name", ...(edit ? ["State"] : []), "Changed"]}>
              {reports.map((r) => (
                <ListRow
                  key={r.id}
                  title={r.published_version ? <Link to={`/reports/${r.id}`}>{r.name}</Link> : r.name}
                  cells={[...(edit ? [<ReportState report={r} />] : []), shortDate(r.updated_at)]}
                  actions={
                    edit && (
                      <>
                        <Button kind="quiet" href={`/design/${r.id}`} label={`Design ${r.name}`}>
                          Design
                        </Button>
                        {r.published_version && mail.data?.available && (
                          <IconButton
                            label={`Send ${r.name} on a schedule`}
                            onClick={() => setAsking({ what: "schedule", report: r })}
                          >
                            <CalendarClock size={16} aria-hidden />
                          </IconButton>
                        )}
                        {remove(`/reports/${r.id}`, r.name)}
                      </>
                    )
                  }
                />
              ))}
            </List>
          )}
          {edit && datasets.length > 0 && (
            <List title="Shared datasets" heads={["Name", "Changed"]}>
              {datasets.map((d) => (
                <ListRow
                  key={d.id}
                  title={d.name}
                  cells={[shortDate(d.updated_at)]}
                  actions={
                    <>
                      <Button
                        kind="quiet"
                        onClick={() => setAsking({ what: "dataset", id: d.id })}
                        label={`Edit ${d.name}`}
                      >
                        Edit
                      </Button>
                      {remove(`/datasets/${d.id}`, d.name)}
                    </>
                  }
                />
              ))}
            </List>
          )}
          {edit && files.length > 0 && (
            <List title="Files" heads={["Name", "Size", "Uploaded"]}>
              {files.map((f) => (
                <ListRow
                  key={f.id}
                  title={
                    <a href={`/api/files/${f.id}`} download={f.name}>
                      {f.name}
                    </a>
                  }
                  cells={[fileSize(f.size), shortDate(f.created_at)]}
                  actions={remove(`/files/${f.id}`, f.name)}
                />
              ))}
            </List>
          )}
        </>
      )}
      <input
        ref={upload}
        type="file"
        hidden
        accept=".csv,.xlsx,.json,.sqlite,.sqlite3,.db,.png,.jpg,.jpeg"
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) void sendFile(file);
        }}
      />
      <input
        ref={rdl}
        type="file"
        hidden
        accept=".rdl"
        aria-label="Report from SSRS"
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) void convert(file);
        }}
      />
      {asking?.what === "import" && folder && (
        <Suspense>
          <ImportDialog imported={asking.imported} folderId={folder.id} onClose={close} />
        </Suspense>
      )}
      {asking?.what === "new-folder" && (
        <NameDialog
          title={asking.parent && folder ? `New folder inside ${folder.name}` : "New folder"}
          action="Create folder"
          onClose={close}
          onDone={async (name) => {
            const made = await api.post<string>("/folders", { parent_id: asking.parent, name });
            refresh();
            await navigate(`/folders/${made}`);
          }}
        />
      )}
      {asking?.what === "rename-folder" && folder && (
        <NameDialog
          title="Rename the folder"
          action="Rename"
          initial={folder.name}
          onClose={close}
          onDone={async (name) => {
            await api.put(`/folders/${folder.id}`, { name });
            refresh();
          }}
        />
      )}
      {asking?.what === "share" && folder && <ShareDialog folder={folder} onClose={close} />}
      {asking?.what === "dataset" && folder && (
        <Suspense>
          <SharedDatasetDialog
            id={asking.id}
            folderId={folder.id}
            onClose={() => {
              close();
              refresh();
            }}
          />
        </Suspense>
      )}
      {asking?.what === "schedule" && <ScheduleDialog report={asking.report} onClose={close} />}
      {asking?.what === "delete" && (
        <ConfirmDialog
          title={`Delete ${asking.name}?`}
          action="Delete"
          onClose={close}
          onConfirm={async () => {
            await api.delete(asking.path);
            refresh();
            if (asking.leave) await navigate("/");
          }}
        >
          <p>This cannot be undone.</p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function ReportState({ report }: { report: Contents["reports"][number] }) {
  if (!report.published_version) return <Tag>Draft</Tag>;
  if (report.published_version === report.latest_version) return <Tag tone="on">Published</Tag>;
  return <Tag tone="changed">Published, with newer changes</Tag>;
}

function fileSize(bytes: number) {
  if (bytes < 1024) return `${bytes} bytes`;
  const mega = bytes / 1024 / 1024;
  return mega < 1 ? `${Math.round(bytes / 1024)} KB` : `${mega.toFixed(1)} MB`;
}

export function NameDialog({
  title,
  action,
  initial = "",
  children,
  onDone,
  onClose,
}: {
  title: string;
  action: string;
  initial?: string;
  children?: ReactNode;
  onDone: (name: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const [name, setName] = useState(initial);
  const [error, setError] = useState<unknown>(null);
  return (
    <Dialog
      title={title}
      size="small"
      onClose={onClose}
      onSubmit={() => onDone(name.trim()).then(onClose, setError)}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!name.trim()}>
            {action}
          </Button>
        </>
      }
    >
      {children}
      <TextField label="Name" value={name} onChange={setName} required autoFocus />
      <ErrorNote error={error} />
    </Dialog>
  );
}

const ACCESS = [
  ["", "No access"],
  ["view", "Can run reports"],
  ["edit", "Can design reports"],
] as const;

function ShareDialog({ folder, onClose }: { folder: Folder; onClose: () => void }) {
  const users = useQuery({ queryKey: ["users"], queryFn: () => api.get<User[]>("/users") });
  const grants = useQuery({
    queryKey: ["grants", folder.id],
    queryFn: () => api.get<Grant[]>(`/folders/${folder.id}/grants`),
    gcTime: 0,
  });
  const [changed, setChanged] = useState<Record<string, "" | Grant["access"]>>({});
  const [error, setError] = useState<unknown>(null);
  const accessOf = (id: string) => changed[id] ?? grants.data?.find((g) => g.user_id === id)?.access ?? "";
  // Administrators can always do everything.
  const people = (users.data ?? []).filter((u) => u.role !== "admin" && !u.disabled);
  const save = async () => {
    const kept = (grants.data ?? []).map((g) => g.user_id).filter((id) => !people.some((p) => p.id === id));
    const all = [...people.map((p) => p.id), ...kept].map((user_id) => ({ user_id, access: accessOf(user_id) }));
    try {
      await api.put(
        `/folders/${folder.id}/grants`,
        all.filter((g) => g.access),
      );
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title={`Who can see ${folder.name}`}
      onClose={onClose}
      onSubmit={() => void save()}
      dirty={Object.keys(changed).length > 0}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!grants.isSuccess || !users.isSuccess}>
            Save
          </Button>
        </>
      }
    >
      <p className="muted">Administrators can always see and change every folder.</p>
      <ErrorNote error={users.error ?? grants.error ?? error} />
      {users.isSuccess && people.length === 0 && <p>There is nobody else yet. Add people first.</p>}
      {grants.isSuccess &&
        people.map((p) => (
          <div key={p.id} className="row">
            <label className="grow" htmlFor={`access-${p.id}`}>
              {p.display_name}
            </label>
            <div>
              <Select
                id={`access-${p.id}`}
                value={accessOf(p.id)}
                // Viewers cannot design, whatever a folder says.
                options={p.role === "viewer" ? ACCESS.slice(0, 2) : ACCESS}
                onChange={(access) => setChanged({ ...changed, [p.id]: access })}
              />
            </div>
          </div>
        ))}
    </Dialog>
  );
}
