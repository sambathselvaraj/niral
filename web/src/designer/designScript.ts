// Everything around design scripts that needs no page: what they declare, what can be
// inserted into them, and going from drag and drop to a script and back.
import { api } from "../api";
import type { Prompt, Report } from "../types";
import type { Suggestion } from "../ui/CodeEditor";
import { declaredNames } from "./model";
import { edit, useDesigner } from "./store";

/** The component that problems in a design script belong to. */
export const DESIGN_SCRIPT = "Design script";

/** From now on the script is what counts. It can be undone like any other change. */
export function takeOver(script: string) {
  edit((draft) => {
    draft.design = script;
  });
}

/** Runs the script with the values of the last preview, and goes on with what it made. */
export async function turnBack() {
  const { id, report, values } = useDesigner.getState();
  const body = { report_id: id, definition: report };
  const prompts = await api.post<Prompt[]>("/draft/prompts", body);
  const known = prompts.filter((p) => p.name in values);
  const params = Object.fromEntries(known.map((p) => [p.name, values[p.name]]));
  const made = await api.post<Report>("/draft/design", { ...body, params });
  edit((draft) => {
    Object.assign(draft, made);
    delete draft.design;
  });
}

/**
 * The line that a piece goes on, counted from 1. Pieces of the page are indented. They go to the
 * cursor if it is inside `layout`, or else to its end. All others go right before `layout`.
 */
export function lineFor(piece: string, code: string, cursor: number) {
  const lines = code.split("\n");
  const start = lines.findIndex((line) => /^fn layout\b/.test(line));
  const end = lines.findIndex((line, i) => i > start && line.startsWith("}"));
  if (start < 0 || end < 0) return cursor;
  if (piece.startsWith(" ")) return cursor > start + 1 && cursor <= end + 1 ? cursor : end + 1;
  let before = start;
  while (lines[before - 1]?.startsWith("//")) before--;
  return before + 1;
}

const place = (y: number, width: number, height: number) =>
  `x: 0, y: ${y ? `mm(${y})` : 0}, width: mm(${width}), height: mm(${height})`;

/** Pieces of a layout, written for this dataset and one of its fields. */
export function snippets(dataset: string, field: string): [string, Suggestion[]][] {
  const data = `data[${JSON.stringify(dataset)}]`;
  const quoted = JSON.stringify(dataset);
  const value = /^[A-Za-z_]\w*$/.test(field) ? `.${field}` : `[${JSON.stringify(field)}]`;
  const expression = (text: string) => `expr(${JSON.stringify(text)})`;
  const cell = (text: string, more = "") => `#{ content: #{ type: "text", text: ${text}${more} } }`;
  const bold = ", style: #{ bold: true }";
  return [
    [
      "Components",
      [
        { label: "Text", insert: `    report.body.add(#{ type: "text", ${place(0, 80, 6)}, text: "Hello" });\n` },
        {
          label: "Table",
          insert: `    report.body.add(#{
        type: "tablix", ${place(0, 60, 14)},
        dataset: ${quoted}, columns: [mm(60)],
        rows: [
            #{ height: mm(7), cells: [${cell(JSON.stringify(field), bold)}] },
            #{ height: mm(7), cells: [${cell(expression(`fields${value}`))}] }
        ],
        row_groups: [#{ repeat: true }, #{ group: #{ name: "Rows" } }]
    });\n`,
        },
        {
          label: "Chart",
          insert: `    report.body.add(#{
        type: "chart", ${place(0, 120, 70)},
        dataset: ${quoted}, form: "column", category: ${expression(`fields${value}`)},
        values: [#{ value: ${expression("count()")}, label: "Rows" }]
    });\n`,
        },
        {
          label: "Line",
          insert: `    report.body.add(#{ type: "line", ${place(0, 180, 0)}, thickness: mm(0.3) });\n`,
        },
        {
          label: "Rectangle",
          insert: `    report.body.add(#{
        type: "rectangle", ${place(0, 80, 20)}, background: "#eef0fb",
        items: [#{ type: "text", x: mm(2), y: mm(2), width: mm(70), height: mm(6), text: "Inside" }]
    });\n`,
        },
        {
          label: "Barcode",
          insert: `    report.body.add(#{ type: "barcode", ${place(0, 30, 30)}, symbology: "qr", value: "12345" });\n`,
        },
      ],
    ],
    [
      "Logic",
      [
        {
          label: "A page for each value",
          insert: `    let y = 0;
    for value in ${data}.distinct(${JSON.stringify(field)}) {
        let rows = ${data}.matching(${JSON.stringify(field)}, value);
        report.body.add(#{
            type: "text", x: 0, y: y, width: mm(180), height: mm(8), new_page: true,
            text: \`\${value}: \${rows.len()} rows\`
        });
        y += mm(20);
    }\n`,
        },
        {
          label: "Loop over rows",
          insert: `    for row in ${data} {
        let value = row${value};
    }\n`,
        },
        { label: "Condition", insert: `    if ${data}.is_empty() {\n    } else {\n    }\n` },
        {
          label: "Page numbers",
          insert: `    report.page_footer.height = mm(10);
    report.page_footer.add(#{
        type: "text", ${place(2, 60, 6)},
        text: expr("\`Page \${globals.page} of \${globals.total_pages}\`")
    });\n`,
        },
        {
          label: "Function",
          insert: `fn total(rows, column) {
    let sum = 0;
    for row in rows { sum += row[column]; }
    sum
}\n`,
        },
      ],
    ],
    [
      "Outside of layout",
      [
        {
          label: "Parameter",
          insert: `report.add_parameter(#{ name: "year", type: "integer", label: "Year", "default": 2026 });\n`,
        },
        {
          label: "Typed-in rows",
          insert: `report.add_dataset(#{ name: "Typed", source: #{
    type: "manual",
    columns: [#{ name: "city", type: "text" }, #{ name: "amount", type: "decimal" }],
    rows: [["Chennai", 12.5], ["Berlin", ()]]
} });\n`,
        },
      ],
    ],
  ];
}

/** A dataset on a connection, ready for its SQL. */
export const querySnippet = (connection: string) => `report.add_dataset(#{ name: "Query", source: #{
    type: "query",
    connection: "${connection}",
    sql: \`SELECT 1 AS id\`
} });\n`;

export const imageSnippet = (id: string) =>
  `    report.body.add(#{ type: "image", ${place(0, 40, 20)}, source: "${id}" });\n`;

export const subreportSnippet = (id: string) =>
  `    report.body.add(#{ type: "subreport", ${place(0, 180, 30)}, report: "${id}", parameters: #{} });\n`;

export const sharedSnippet = (name: string, id: string) =>
  `report.add_dataset(#{ name: ${JSON.stringify(name)}, source: #{ type: "shared", id: "${id}" } });\n`;

const API: [string, string][] = [
  ["report.body.add(#{ })", "Adds a component"],
  ["report.page_header.add(#{ })", "Adds a component to every page"],
  ["report.page_footer.add(#{ })", "Adds a component to every page"],
  ["report.page_header.height", "Height of the header"],
  ["report.page_footer.height", "Height of the footer"],
  ["report.page.width", "Width of the paper"],
  ["report.page.height", "Height of the paper"],
  ["report.name", "Name of the report"],
  ["mm(10)", "Millimetres, for every length"],
  ['expr("fields.name")', "Worked out while the page is filled"],
  ["quoted(value)", "A value inside an expression"],
  ["new_page: true", "Starts a new page with this component"],
];

export function designSuggestions(report: Report): Suggestion[] {
  const { parameters, datasets } = declaredNames(report);
  return [
    ...API.map(([label, detail]) => ({ label, detail })),
    ...datasets.flatMap((name) => {
      const data = /^[A-Za-z_]\w*$/.test(name) ? `data.${name}` : `data[${JSON.stringify(name)}]`;
      return [
        { label: data, detail: "rows" },
        { label: `${data}.distinct("")`, detail: "different values of a field" },
        { label: `${data}.matching("", value)`, detail: "rows with a value" },
        { label: `${data}.len()`, detail: "number of rows" },
      ];
    }),
    ...parameters.map((name) => ({ label: `params.${name}`, detail: "parameter" })),
  ];
}
