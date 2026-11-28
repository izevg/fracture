import { describe, expect, it } from "vitest";

import { IPC_CODE_COPY, IPC_ERROR_COPY, ipcErrorCopy, parseIpcErrorKind } from "./errorCopy";
import { DEFAULT_MIXED_PORT } from "@/shared/constants";

describe("errorCopy", () => {
  it("maps every IpcErrorKind to Russian copy", () => {
    expect(ipcErrorCopy({ kind: "engine", message: "boom" })).toBe(
      IPC_ERROR_COPY.engine,
    );
    expect(parseIpcErrorKind({ error: { kind: "subscription" } })).toBe(
      "subscription",
    );
    expect(ipcErrorCopy(new Error(JSON.stringify({ kind: "unauthorized" })))).toBe(
      IPC_ERROR_COPY.unauthorized,
    );
  });

  it("prefers user_message from a real ProxyError, kind copy as fallback", () => {
    const full = {
      kind: "engine",
      code: "engine.start_failed",
      user_message: `Порт ${DEFAULT_MIXED_PORT} занят`,
    };
    expect(ipcErrorCopy(full)).toBe(`Порт ${DEFAULT_MIXED_PORT} занят`);
    expect(ipcErrorCopy({ error: full })).toBe(`Порт ${DEFAULT_MIXED_PORT} занят`);
    expect(ipcErrorCopy(new Error(JSON.stringify(full)))).toBe(`Порт ${DEFAULT_MIXED_PORT} занят`);
    expect(ipcErrorCopy({ ...full, user_message: "  " })).toBe(IPC_ERROR_COPY.engine);
    expect(ipcErrorCopy({ kind: "io" })).toBe(IPC_ERROR_COPY.io);
  });

  it("does not treat a malformed payload as ProxyError", () => {
    expect(ipcErrorCopy({ kind: "bogus", code: "x", user_message: "hi" })).toBe(
      IPC_ERROR_COPY.internal,
    );
  });

  it("maps subscription.source_change_requires_install by code", () => {
    expect(
      ipcErrorCopy({
        kind: "invalid_input",
        code: "subscription.source_change_requires_install",
        user_message: "The subscription source can only be changed by installing a subscription.",
      }),
    ).toBe(IPC_CODE_COPY["subscription.source_change_requires_install"]);
  });

  it("ignores inherited prototype members as codes", () => {
    const out = ipcErrorCopy({
      kind: "invalid_input",
      code: "constructor",
      user_message: "plain message",
    });
    expect(typeof out).toBe("string");
    expect(out).not.toContain("function");
  });
});
