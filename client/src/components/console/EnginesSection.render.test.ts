import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import {
  historyWords,
  installBody,
  parseEnginesOverview,
  parseServedDictionaries,
} from "../../api/engines";
import { readLp } from "../../crypto/bytes";
import {
  EnginesSectionView,
  keptWords,
  secretWords,
  shortFingerprint,
  trustWords,
} from "./EnginesSection";
import { overviewJson } from "./EnginesSection.fixture";

// Admin › Engines (ADR-0044 Phase 5, card research-engines-pastes). The JSON is the shape
// `engines.rs::overview` and `engines.rs::served` answer.

const enc = new TextEncoder();
const bytes = (v: unknown) => enc.encode(JSON.stringify(v));
const noop = () => {};

function render(json: unknown = overviewJson) {
  return renderToStaticMarkup(
    createElement(EnginesSectionView, {
      overview: parseEnginesOverview(bytes(json)),
      busy: false,
      error: null,
      notice: null,
      onInstall: noop,
      onSetState: noop,
      onExport: noop,
      onTrust: noop,
      onUntrust: noop,
    }),
  );
}

describe("Admin › Engines", () => {
  it("shows whose key vouches, and unvouched with the fingerprint otherwise", () => {
    const html = render();
    expect(html).toContain("Vouched: Fathom");
    expect(html).toContain("Unvouched, not signed");
    expect(html).toContain("Unvouched, key 9999 3c4d 5e6f 7081 …");
  });

  it("says which platforms still get the shipped dictionary when their engine is off", () => {
    expect(render()).not.toContain('data-testid="admin-engines-floor"');
    const html = render({ ...overviewJson, floor: ["junos-srx", "junos-ex"] });
    const note = html.slice(html.indexOf('data-testid="admin-engines-floor"'));
    expect(note.slice(0, note.indexOf("</p>"))).toContain(
      "Still guarded: junos-srx, junos-ex.",
    );
  });

  it("offers the Different signer tick beside Downgrade", () => {
    const html = render();
    expect(html).toContain('data-testid="admin-engines-downgrade"');
    expect(html).toContain('data-testid="admin-engines-new-signer"');
  });

  it("names a platform whose dictionary names no secrets, and says its pastes are refused", () => {
    const html = render();
    expect(html).toContain("names no secrets");
    expect(html).toContain("names 14 secrets");
    expect(html).toContain('data-testid="admin-engines-unproven"');
    // A disabled engine with secrets does not join the warning; only enabled ones do.
    const warning = html.slice(
      html.indexOf('data-testid="admin-engines-unproven"'),
    );
    expect(warning.slice(0, warning.indexOf("</p>"))).toMatch(
      />eos\b(?!.*opnsense)/,
    );
    // ADR-0044 Rule 2: the paste is refused, not merely warned about.
    expect(warning.slice(0, warning.indexOf("</p>"))).toContain("is refused until");
  });

  it("lists a removed engine with the highest version it had, and no buttons for it", () => {
    const html = render();
    expect(html).toContain("old (had version 3)");
    expect(html).not.toContain('data-testid="admin-engine-old"');
  });

  it("says so when there are no engines and no keys", () => {
    const html = render({
      ...overviewJson,
      engines: [],
      keys: [],
      history: [],
    });
    expect(html).toContain(
      "No engines are installed, so nobody can paste a config.",
    );
    expect(html).toContain("No keys yet, so every engine shows as unvouched.");
  });

  it("carries no emoji", () => {
    expect(render()).not.toMatch(/\p{Extended_Pictographic}/u);
  });

  it("words", () => {
    expect(secretWords(1)).toBe("names 1 secret");
    expect(shortFingerprint("aaaa bbbb")).toBe("aaaa bbbb");
    expect(
      trustWords({ trust: "vouched", author: null, fingerprint: null }),
    ).toBe("Vouched: a listed key");
    const h = parseEnginesOverview(bytes(overviewJson)).history;
    expect(h.map(historyWords)).toEqual([
      "juniper version 2 installed by an admin (upgrade).",
      "old removed by an admin.",
      "A trusted author key added by the image.",
      "An entry that does not verify.",
    ]);
  });
});

describe("the engine routes’ bodies and answers", () => {
  it("an install is LP(pack) ‖ LP(downgrade) ‖ LP(new signer), each yes or no", () => {
    const body = installBody(new Uint8Array([1, 2, 3]), {
      downgrade: true,
      newSigner: false,
    });
    const first = readLp(body);
    expect([...first.value]).toEqual([1, 2, 3]);
    const second = readLp(first.rest);
    expect(new TextDecoder().decode(second.value)).toBe("yes");
    const third = readLp(second.rest);
    expect(new TextDecoder().decode(third.value)).toBe("no");
    expect(third.rest.length).toBe(0);
  });

  it("reads what the server serves the browser gate", () => {
    const served = parseServedDictionaries(
      bytes({
        engines: [
          {
            engine: "juniper",
            name: "Juniper",
            version: 2,
            platforms: ["junos-srx"],
            trust: "unsigned",
            author: null,
            fingerprint: null,
          },
        ],
        dictionaries: [
          {
            platform: "junos-srx",
            engine: "juniper",
            files: [{ name: "system.yaml", source: "platform: junos-srx\n" }],
          },
        ],
      }),
    );
    expect(served.dictionaries[0].files[0].name).toBe("system.yaml");
    expect(served.engines[0].trust).toBe("unsigned");
    expect(() =>
      parseServedDictionaries(
        bytes({ engines: [], dictionaries: [{ platform: "x" }] }),
      ),
    ).toThrow();
  });

  it("says how many designs keep a version, and which older ones", () => {
    const [first] = parseEnginesOverview(bytes(overviewJson)).engines;
    expect(keptWords({ ...first, version: 3, kept: [] })).toBeNull();
    expect(keptWords({ ...first, version: 3, kept: [{ version: 3, designs: 1 }] })).toBe("Pinned by 1 design.");
    expect(
      keptWords({
        ...first,
        version: 3,
        kept: [
          { version: 1, designs: 2 },
          { version: 2, designs: 0 },
          { version: 3, designs: 4 },
        ],
      }),
    ).toBe("Pinned by 6 designs (2 on version 1).");
  });
});
