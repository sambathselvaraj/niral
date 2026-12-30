import { expect, test } from "vitest";
import { readResult, startAddress } from "./sso";

test("only known results are shown", () => {
  expect(readResult("?sso=linked")).toMatchObject({ error: false });
  expect(readResult("?a=b&sso=denied")).toMatchObject({ error: true });
  for (const other of ["", "?sso=", "?sso=toString", "?sso=<b>hello</b>"]) expect(readResult(other)).toBeNull();
});

test("the wanted page survives", () => {
  expect(startAddress("zoho", "/reports/1?year=2026&a=b")).toBe(
    "/api/sso/start?provider=zoho&to=%2Freports%2F1%3Fyear%3D2026%26a%3Db",
  );
});
