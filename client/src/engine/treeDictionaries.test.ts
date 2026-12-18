// `treeDictionaries.ts` is for tests only: the app reads dictionaries from the
// server (ADR-0044 Phase 5), and a second compiled-in copy would be a stale gate
// the operator never chose. This fails if any file but a test imports it.
import { describe, expect, it } from "vitest";

const sources = import.meta.glob(["../**/*.ts", "../**/*.tsx"], {
  eager: true,
  query: "?raw",
  import: "default",
}) as Record<string, string>;

describe("the tree dictionaries stay out of the app", () => {
  it("is imported by tests only", () => {
    const importers = Object.entries(sources)
      .filter(
        ([path]) =>
          !/\.test\.tsx?$/.test(path) && !path.endsWith("/treeDictionaries.ts"),
      )
      .filter(([, text]) =>
        /from ['"][./]*(engine\/)?treeDictionaries['"]/.test(text),
      )
      .map(([path]) => path);
    expect(importers).toEqual([]);
    // The check reads real files: it found this one.
    expect(
      Object.keys(sources).some((p) => p.endsWith("treeDictionaries.ts")),
    ).toBe(true);
  });
});
