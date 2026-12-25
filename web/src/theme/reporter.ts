// Reporter's look: a two-color press. Ultramarine ink on cool paper, with vermilion for the
// printers' marks: selection, guides and crop marks. Crimson is kept for errors.
// After a change, run `npm run theme` to rebuild the files in ./built.
import { themePalette } from "@astryxdesign/core/palette";
import { defineTheme } from "@astryxdesign/core/theme";
import { neutralTheme } from "@astryxdesign/theme-neutral";

const sans = { family: "Archivo Variable", fallbacks: "system-ui, sans-serif" };

export const reporterTheme = defineTheme({
  name: "reporter",
  extends: neutralTheme,
  palette: themePalette({
    accent: "#3142c4",
    neutral: "#6a6d80",
    danger: "#b3143f",
    recipe: "astryx-oklch-v2",
  }),
  typography: {
    scale: { base: 14, ratio: 1.22 },
    body: sans,
    heading: { ...sans, weights: { 1: "bold", 2: "bold", 3: "bold", 4: "bold" } },
    code: { family: "Noto Sans Mono", fallbacks: "ui-monospace, monospace" },
  },
  // Cut paper: nearly square corners.
  radius: { base: 3, multiplier: 1 },
  tokens: {
    // Ink is never quite black.
    "--color-text-primary": ["#171a2e", "#eff0f7"],
    "--color-background-body": ["#f3f4f9", "#12141f"],
    "--color-background-surface": ["#ffffff", "#1b1e2d"],
    "--color-success-muted": ["#dfe3fb", "#2b3263"],
    "--color-on-success-muted": ["#26338f", "#c3caff"],
    "--color-info-muted": ["#ffe3d6", "#54291a"],
    "--color-on-info-muted": ["#8c2f0c", "#ffc3a8"],
    "--radius-inner": "2px",
    "--radius-element": "4px",
    "--radius-container": "6px",
  },
  components: {
    // States are stamped on lightly, so that they do not compete with the buttons.
    badge: {
      "variant:success": { backgroundColor: "var(--color-success-muted)", color: "var(--color-on-success-muted)" },
      "variant:info": { backgroundColor: "var(--color-info-muted)", color: "var(--color-on-info-muted)" },
      "variant:error": { backgroundColor: "var(--color-error-muted)", color: "var(--color-on-error-muted)" },
    },
  },
  localTokens: {
    // The rail beside every page, the desk the paper lies on, and the marks drawn over it.
    "--reporter-rail": "#181c45",
    "--reporter-desk": ["#cfd2e1", "#0a0b13"],
    "--reporter-mark": ["#f0480f", "#ff7a47"],
  },
});
