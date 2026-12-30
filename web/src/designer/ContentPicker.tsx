import { useQuery } from "@tanstack/react-query";
import { Upload } from "lucide-react";
import { type ReactNode, useRef, useState } from "react";
import { api, errorText } from "../api";
import { canDesign, useFolders } from "../session";
import type { Contents } from "../types";
import { Button, ErrorNote, Field, Select } from "../ui";

interface PickerProps {
  list: "files" | "datasets";
  label: ReactNode;
  folderId: string;
  kinds?: string[];
  value: string;
  onChange: (id: string, name: string) => void;
}

/** Chooses a file or shared dataset from any folder the person can see. */
export function ContentPicker({ list, label, folderId, kinds, value, onChange }: PickerProps) {
  const folders = useFolders();
  const [folder, setFolder] = useState(folderId);
  const [error, setError] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const contents = useQuery({
    queryKey: ["folder", folder],
    enabled: folder !== "",
    queryFn: () => api.get<Contents>(`/folders/${folder}`),
  });
  const entries =
    list === "files"
      ? (contents.data?.files ?? []).filter((f) => !kinds || kinds.includes(f.kind))
      : (contents.data?.datasets ?? []);
  const elsewhere = value !== "" && contents.isSuccess && !entries.some((e) => e.id === value);
  const upload = async (file: File) => {
    setError("");
    try {
      const id = await api.upload(folder, file);
      await contents.refetch();
      onChange(id, file.name);
    } catch (e) {
      setError(errorText(e));
    }
  };
  return (
    <>
      <div className="columns">
        <Field label="Folder">
          {(ids) => (
            <Select
              {...ids}
              value={folder}
              options={[
                ...(folderId ? [] : [["", "Choose…"] as const]),
                ...(folders.data ?? []).map((f) => [f.id, f.name] as const),
              ]}
              onChange={setFolder}
            />
          )}
        </Field>
        <Field label={label}>
          {(ids) => (
            <select
              {...ids}
              value={elsewhere ? "other" : value}
              onChange={(e) => {
                const entry = entries.find((f) => f.id === e.target.value);
                if (entry) onChange(entry.id, entry.name);
              }}
            >
              <option value="">{entries.length ? "Choose…" : "Nothing in this folder"}</option>
              {elsewhere && <option value="other">Chosen from another folder</option>}
              {entries.map((f) => (
                <option key={f.id} value={f.id}>
                  {f.name}
                </option>
              ))}
            </select>
          )}
        </Field>
        {list === "files" && canDesign(folders.data?.find((f) => f.id === folder)) && (
          <Button onClick={() => input.current?.click()} icon={<Upload size={14} aria-hidden />}>
            Upload a file
          </Button>
        )}
      </div>
      <input
        ref={input}
        type="file"
        hidden
        accept={kinds?.map((k) => `.${k}`).join()}
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) void upload(file);
        }}
      />
      {error && <ErrorNote error={new Error(error)} />}
    </>
  );
}
