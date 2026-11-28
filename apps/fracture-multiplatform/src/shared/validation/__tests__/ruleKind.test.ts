import { describe, expect, it } from "vitest";

import { inferRuleKind } from "@/shared/validation/validation";

describe("inferRuleKind (mirrors Rust IpAddr parse)", () => {
  it.each([
    ["1.2.3.4", "ip"],
    ["::1", "ip"],
    ["1::", "ip"],
    ["2001:db8::1", "ip"],
    ["::ffff:1.2.3.4", "ip"],
    ["1:2:3:4:5:6:7:8", "ip"],
    ["10.0.0.0/8", "cidr"],
    ["1.2.3", "domain"],
    ["1.2.3.4.5", "domain"],
    ["256.1.1.1", "domain"],
    ["1:2", "domain"],
    ["1:2:3:4:5:6:7:8:9", "domain"],
    ["1::2::3", "domain"],
    ["example.com", "domain"],
    ["  1.2.3.4  ", "ip"],
  ] as const)("%s -> %s", (value, kind) => {
    expect(inferRuleKind(value)).toBe(kind);
  });
});
