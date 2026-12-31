import { Markdown } from "@astryxdesign/core/Markdown";
import { Outline, useOutlineFromMarkdown } from "@astryxdesign/core/Outline";
import { useEffect } from "react";
import { useLocation } from "react-router";
import setup from "../../../docs/admin-guide.md?raw";
import guide from "../../../docs/user-guide.md?raw";
import { version } from "../../package.json";
import { BRAND } from "../brand";
import { useUser } from "../session";
import { Empty, useTitle } from "../ui";

/** The user guide. Its text is `docs/user-guide.md`. */
export function Help() {
  useTitle("Help");
  return <Guide>{guide}</Guide>;
}

/** How to set up the server, for administrators. Its text is `docs/admin-guide.md`. */
export function SetupHelp() {
  useTitle("Setup guide");
  if (useUser().role !== "admin") {
    return (
      <div className="page">
        <Empty title="This guide is for administrators" />
      </div>
    );
  }
  // In the folder the guides are files next to each other, and here they are pages.
  return <Guide>{setup.replaceAll("](user-guide.md", "](/help")}</Guide>;
}

function Guide({ children }: { children: string }) {
  const { hash } = useLocation();
  const headings = useOutlineFromMarkdown(children);
  // The page is loaded when it is first needed, so the browser looked for the heading too early.
  useEffect(() => {
    if (hash) document.getElementById(decodeURIComponent(hash.slice(1)))?.scrollIntoView();
  }, [hash]);
  return (
    <div className="page help">
      <Outline
        className="help-contents"
        items={headings.filter((h) => h.level === 2 || h.level === 3)}
        density="compact"
      />
      <div className="help-text">
        <Markdown contentWidth="75ch">{children}</Markdown>
        <p className="hint">
          {BRAND} {version}
        </p>
      </div>
    </div>
  );
}
