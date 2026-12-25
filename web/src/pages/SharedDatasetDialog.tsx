import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { api } from "../api";
import { DatasetEditor, newSource } from "../designer/DatasetEditor";
import { newReport } from "../designer/model";
import type { Values } from "../run/ParamForm";
import { canWriteCode, useUser } from "../session";
import type { Dataset, Parameter, Sample } from "../types";
import { Button, Dialog, ErrorNote } from "../ui";

interface Props {
  id: string | null;
  folderId: string;
  onClose: () => void;
}

export function SharedDatasetDialog({ id, folderId, onClose }: Props) {
  const stored = useQuery({
    queryKey: ["dataset", id],
    enabled: id !== null,
    queryFn: () => api.get<Dataset>(`/datasets/${id}`),
    gcTime: 0,
    staleTime: Infinity,
  });
  const canCode = canWriteCode(useUser());
  if (id === null) {
    const blank = { name: "", source: newSource(canCode ? "query" : "file"), column_types: [], transform: null };
    return <Editor id={null} start={blank} folderId={folderId} onClose={onClose} />;
  }
  if (stored.data) return <Editor id={id} start={stored.data} folderId={folderId} onClose={onClose} />;
  return (
    <Dialog title="Shared dataset" onClose={onClose}>
      {stored.error ? <ErrorNote error={stored.error} /> : <p>Loading…</p>}
    </Dialog>
  );
}

function Editor({ id, start, folderId, onClose }: Props & { start: Dataset }) {
  const canCode = canWriteCode(useUser());
  const [first] = useState(start);
  const [dataset, setDataset] = useState(first);
  const [added, setAdded] = useState<Parameter[]>([]);
  const [values, setValues] = useState<Values>({});
  const [error, setError] = useState<unknown>(null);
  // Tried out inside a report made for the purpose.
  const load = (now: Dataset) => {
    const definition = { ...newReport("Trial"), datasets: [{ ...now, name: "Trial" }], parameters: added };
    const params = Object.fromEntries(added.map((p) => [p.name, values[p.name] ?? null]));
    return api.post<Sample>("/draft/data", { report_id: null, definition, dataset: "Trial", params });
  };
  const save = async () => {
    const named = { ...dataset, name: dataset.name.trim() };
    try {
      if (id) await api.put(`/datasets/${id}`, named);
      else await api.post("/datasets", { folder_id: folderId, definition: named });
      onClose();
    } catch (e) {
      setError(e);
    }
  };
  return (
    <Dialog
      title={id ? `Shared dataset ${start.name}` : "New shared dataset"}
      size="large"
      onClose={onClose}
      onSubmit={() => void save()}
      dirty={dataset !== first}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" kind="primary" disabled={!dataset.name.trim()}>
            Save
          </Button>
        </>
      }
    >
      <p className="muted">Everyone who can design reports in this folder can use it, without seeing the query.</p>
      <DatasetEditor
        value={dataset}
        onChange={setDataset}
        folderId={folderId}
        shared
        canCode={canCode}
        known={[]}
        added={added}
        onAdded={setAdded}
        values={values}
        onValues={setValues}
        load={load}
      />
      <ErrorNote error={error} />
    </Dialog>
  );
}
