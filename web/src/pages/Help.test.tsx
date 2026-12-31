import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, expect, it } from "vitest";
import setup from "../../../docs/admin-guide.md?raw";
import guide from "../../../docs/user-guide.md?raw";
import type { Role } from "../types";
import { Help, SetupHelp } from "./Help";

afterEach(cleanup);

function show(page: React.ReactNode, role: Role = "viewer") {
  const queries = new QueryClient();
  queries.setQueryData(["me"], { role });
  return render(
    <QueryClientProvider client={queries}>
      <MemoryRouter>{page}</MemoryRouter>
    </QueryClientProvider>,
  ).container;
}

/** The headings that `text` links to with `before`, and that are not on the page. */
function missing(text: string, before: string, page: HTMLElement, more: string[] = []) {
  const targets = text.split(`](${before}#`).slice(1).map((rest) => rest.slice(0, rest.indexOf(")")));
  expect(targets.length).toBeGreaterThan(0);
  return [...targets, ...more].filter((id) => !page.querySelector(`[id="${id}"]`));
}

it("shows the guide, and its links lead somewhere", () => {
  const page = show(<Help />);
  expect(screen.getByRole("heading", { level: 1, name: "User guide" })).toBeTruthy();
  expect(screen.getByRole("navigation", { name: "Table of contents" })).toBeTruthy();
  // The script view links to this one.
  expect(missing(guide, "", page, ["design-scripts"])).toEqual([]);
  expect(missing(setup, "user-guide.md", page)).toEqual([]);
});

it("shows administrators how to set up the server", () => {
  const page = show(<SetupHelp />, "admin");
  expect(screen.getByRole("heading", { level: 1, name: "Setup guide" })).toBeTruthy();
  expect(missing(setup, "", page)).toEqual([]);
  expect(page.textContent).toMatch(/Niral \d+\.\d+\.\d+$/);
  const links = [...page.querySelectorAll("a")].map((a) => a.getAttribute("href"));
  expect(links).toContain("/help#show-people-only-their-own-data");
  expect(links.filter((href) => href?.includes(".md"))).toEqual([]);
});

it("shows the setup guide to nobody else", () => {
  const page = show(<SetupHelp />, "designer");
  expect(page.textContent).toBe("This guide is for administrators");
});
