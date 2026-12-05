import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { encodeQrMatrix } from "../qrMatrix";
import { TvQrCard } from "../TvQrCard";

const quietZone = 4;

describe("encodeQrMatrix", () => {
  it("surrounds the three version 1 finder patterns with a four-module quiet zone", () => {
    const matrix = encodeQrMatrix("Fracture");
    const size = 21 + quietZone * 2;

    expect(matrix).toHaveLength(size);
    for (const [index, row] of matrix.entries()) {
      expect(row).toHaveLength(size);
      if (index < quietZone || index >= size - quietZone) {
        expect(row.every((module) => !module)).toBe(true);
      } else {
        expect([...row.slice(0, quietZone), ...row.slice(-quietZone)].every((module) => !module)).toBe(true);
      }
    }

    const finder = ["1111111", "1000001", "1011101", "1011101", "1011101", "1000001", "1111111"];
    for (const [left, top] of [[4, 4], [18, 4], [4, 18]]) {
      const actual = matrix.slice(top, top + 7).map((row) => row.slice(left, left + 7).map(Number).join(""));
      expect(actual).toEqual(finder);
    }
  });

  it.each([
    [14, 29], [15, 33], [27, 37], [43, 41], [63, 45], [85, 49],
    [107, 53], [123, 57], [150, 57], [153, 61], [181, 65], [213, 65],
  ])("encodes %i ASCII bytes with the smallest supported symbol", (length, size) => {
    const url = "http://192.0.2.1/pair?token=".padEnd(length, "a").slice(0, length);
    const matrix = encodeQrMatrix(url);

    expect(matrix).toHaveLength(size);
    expect(matrix.flat()).toContain(true);
  });

  it("encodes UTF-8 text and rejects payloads above version 10 capacity", () => {
    expect(encodeQrMatrix("Привет")).toHaveLength(29);
    expect(encodeQrMatrix("a")).not.toEqual(encodeQrMatrix("b"));
    expect(() => encodeQrMatrix("a".repeat(214))).toThrow(RangeError);
  });
});

describe("TvQrCard", () => {
  it("renders the pairing URL as crisp SVG modules and announces the pairing status", () => {
    const url = "http://192.0.2.1:8080/pair?code=482917";
    const markup = renderToStaticMarkup(createElement(TvQrCard, {
      url, code: "482-917", status: "Ожидаем передачу с телефона…",
    }));
    const element = new DOMParser().parseFromString(markup, "text/html");
    const svg = element.querySelector("svg[role='img']");
    const size = encodeQrMatrix(url).length;

    expect(svg?.getAttribute("width")).toBe("220");
    expect(svg?.getAttribute("height")).toBe("220");
    expect(svg?.getAttribute("viewBox")).toBe(`0 0 ${size} ${size}`);
    expect(svg?.querySelector("path")?.getAttribute("shape-rendering")).toBe("crispEdges");
    expect(svg?.querySelector("rect")?.getAttribute("fill")).toBe("white");
    expect(svg?.querySelector("path")?.getAttribute("fill")).toBe("black");
    expect(element.body.textContent).toContain("482-917");
    expect(element.querySelector('[role="status"]')?.textContent).toBe("Ожидаем передачу с телефона…");
  });
});
