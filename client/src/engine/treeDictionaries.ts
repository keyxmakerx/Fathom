// The tree's own dictionaries, `corpus/dict/<platform>/*.yaml`, compiled in for
// TESTS ONLY. The app reads them from the server (`GET /engines/dictionaries`,
// ADR-0044 Phase 5), so that what the redaction gate knows is what the
// operator installed; importing this module from app code would put a second,
// stale copy in the bundle. `treeDictionaries.test.ts` fails if any file but a
// test imports it.
//
// The server side holds the matching guarantee: every directory here belongs
// to exactly one of the image's engines (`engine_pack.rs`,
// `every_image_engine_builds_and_passes_its_own_check`), so a test that boots
// these boots what a new server serves.
import type { PlatformDictionary } from "./frames";

const dictFiles = import.meta.glob("../../../corpus/dict/**/*.yaml", {
  eager: true,
  query: "?raw",
  import: "default",
}) as Record<string, string>;

/** Every platform directory under `corpus/dict/` with a `.yaml` file in it, sorted. */
export function allDictPlatforms(): string[] {
  const names = new Set<string>();
  for (const path of Object.keys(dictFiles)) {
    const m = /\/corpus\/dict\/([^/]+)\//.exec(path);
    if (m) names.add(m[1]);
  }
  return [...names].sort();
}

/** One platform's files, sorted by name, as `Dictionary::load` reads them. */
export function treeDictionary(platform: string): PlatformDictionary {
  const marker = `/corpus/dict/${platform}/`;
  const files = Object.entries(dictFiles)
    .filter(([path]) => path.includes(marker))
    .map(([path, source]) => ({
      name: path.slice(path.lastIndexOf("/") + 1),
      source,
    }));
  files.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return { platform, files };
}

/** Every platform's dictionary from the tree: what a new server serves. */
export function treeDictionaries(): PlatformDictionary[] {
  return allDictPlatforms().map(treeDictionary);
}
