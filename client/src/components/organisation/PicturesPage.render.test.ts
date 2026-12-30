import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { NONE_COUNTED, type PictureCount } from "../../api/pictureCount";
import { headline, PicturesView, type Run } from "./PicturesPage";

// Steward › Stored pictures: what the page says, given the state of the count.

const noop = () => undefined;
const view = (run: Run) =>
  renderToStaticMarkup(createElement(PicturesView, { run, onCount: noop }));
const counted = (over: Partial<PictureCount>): PictureCount => ({
  ...NONE_COUNTED,
  designsChecked: 4,
  pictures: 12,
  ...over,
});

describe("Steward › Stored pictures", () => {
  it("says what it does and that it changes nothing, before anything is counted", () => {
    const out = view({ status: "idle" });
    expect(out).toContain("Stored pictures");
    expect(out).toContain("before this server started cleaning them");
    expect(out).toContain("23 December 2026 on");
    expect(out).toContain("It only looks: nothing is changed or deleted.");
    expect(out).toContain("Count them");
    expect(out).not.toContain("steward-pictures-result");
  });

  it("shows progress and disables the button while counting", () => {
    expect(view({ status: "counting", soFar: null })).toContain("Starting…");
    const out = view({
      status: "counting",
      soFar: counted({ designsChecked: 1 }),
    });
    expect(out).toContain("1 design looked at so far.");
    expect(out).toMatch(
      /data-testid="steward-pictures-count"[^>]*disabled|disabled[^>]*data-testid="steward-pictures-count"/,
    );
  });

  it("gives the number that carry metadata, in how many designs", () => {
    const out = view({
      status: "done",
      total: counted({ withMetadata: 5, designsWithMetadata: 2 }),
    });
    expect(out).toContain(
      "5 stored pictures in 2 designs still carry metadata.",
    );
    expect(out).toContain("12 pictures in 4 designs");
    expect(out).toContain("Count again");
    expect(out).toContain("A backup made before then still holds");
    // The lines that are only for a count above nothing stay away when there is nothing.
    for (const id of ["cannot", "svg", "nodraw", "unread", "unreadable"])
      expect(out).not.toContain(`steward-pictures-${id}"`);
  });

  it("says one, and says none, in the right words", () => {
    expect(headline(counted({ withMetadata: 1, designsWithMetadata: 1 }))).toBe(
      "1 stored picture in 1 design still carries metadata.",
    );
    expect(headline(counted({}))).toBe(
      "None of the 12 stored pictures carries metadata.",
    );
    expect(headline(counted({ pictures: 0 }))).toBe(
      "There are no stored pictures to look at.",
    );
  });

  it("names the pictures that cannot be cleaned, the old SVGs, the designs it could not draw on or read, and the files that would not open", () => {
    const out = view({
      status: "done",
      total: counted({
        withMetadata: 2,
        designsWithMetadata: 1,
        cannotClean: 2,
        svgText: 1,
        noDraw: 1,
        designsNotReadable: 3,
        unreadable: 1,
      }),
    });
    expect(out).toContain("2 pictures. Fathom would leave them as they are");
    expect(out).toContain("1 file stored as text before SVG was refused");
    expect(out).toContain("1 picture in designs you cannot draw on");
    expect(out).toContain("3 designs you cannot read.");
    expect(out).toContain("1 file could not be opened.");
    // Designs it could not read are not counted as looked at.
    expect(out).toContain("12 pictures in 1 design");
  });

  it("shows a refusal as a refusal, with no numbers", () => {
    const out = view({
      status: "error",
      message: "You are not allowed to do that.",
    });
    expect(out).toContain("You are not allowed to do that.");
    expect(out).toContain('role="alert"');
    expect(out).not.toContain("steward-pictures-result");
  });
});
