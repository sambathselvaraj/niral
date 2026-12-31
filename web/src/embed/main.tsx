// The page that other websites show in a frame. It is apart from the app, which nobody else may
// put into a frame.
import "../styles.css";
import { Theme } from "@astryxdesign/core/theme";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { visitWith } from "../api";
import { reporterTheme } from "../theme/built/reporter";
import { Announcements } from "../ui";
import { Embed } from "./Embed";

// Browsers do not send this part of the address, so only the page knows it.
visitWith(location.hash.slice(1));

const chosen = new URLSearchParams(location.search).get("theme");
const mode = chosen === "light" || chosen === "dark" ? chosen : "system";
const queries = new QueryClient({ defaultOptions: { queries: { retry: 1, refetchOnWindowFocus: false } } });

const root = document.getElementById("root");
if (root) {
  createRoot(root).render(
    <StrictMode>
      <QueryClientProvider client={queries}>
        <Theme theme={reporterTheme} mode={mode}>
          <Embed />
          <Announcements />
        </Theme>
      </QueryClientProvider>
    </StrictMode>,
  );
}
