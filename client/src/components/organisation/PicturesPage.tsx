// Steward › Stored pictures (2026-12-25). How many pictures saved before Fathom began cleaning
// them on the server (22 December 2026) still carry metadata: where they were taken, which camera,
// a thumbnail. It only counts: nothing is changed, cleaned or deleted. Cleaning them is a separate
// step that is not built. See `crates/fathom-server/src/picture_count.rs`.

import { useCallback, useState } from "react";

import { describeError } from "../../api/invitations";
import { countStoredPictures, type PictureCount } from "../../api/pictureCount";

export type Run =
  | { status: "idle" }
  | { status: "counting"; soFar: PictureCount | null }
  | { status: "error"; message: string }
  | { status: "done"; total: PictureCount };

const plural = (n: number, one: string, many: string) =>
  `${n.toLocaleString("en-GB")} ${n === 1 ? one : many}`;

/** The headline, in words, for a finished count. */
export function headline(c: PictureCount): string {
  if (c.pictures === 0) return "There are no stored pictures to look at.";
  if (c.withMetadata === 0) {
    return `None of the ${plural(c.pictures, "stored picture", "stored pictures")} carries metadata.`;
  }
  return `${plural(c.withMetadata, "stored picture", "stored pictures")} in ${plural(c.designsWithMetadata, "design", "designs")} still ${c.withMetadata === 1 ? "carries" : "carry"} metadata.`;
}

/** The page, given the state of the count. Separate so a test can render it without a server. */
export function PicturesView({
  run,
  onCount,
}: {
  run: Run;
  onCount: () => void;
}) {
  const counting = run.status === "counting";
  const shown =
    run.status === "done"
      ? run.total
      : run.status === "counting"
        ? run.soFar
        : null;
  return (
    <section className="org-page" data-testid="steward-pictures">
      <div className="org-page__title">Stored pictures</div>
      <p className="org-field__hint">
        Pictures saved before this server started cleaning them (Fathom builds
        from 23 December 2026 on) were kept exactly as they came from the camera
        or the file, so they can still carry where they were taken, which camera
        took them and a small copy of the picture. Fathom now cleans every
        picture as it is saved. This counts the older ones. It only looks:
        nothing is changed or deleted.
      </p>
      <p>
        <button
          type="button"
          className="btn"
          disabled={counting}
          onClick={onCount}
          data-testid="steward-pictures-count"
        >
          {counting
            ? "Counting…"
            : run.status === "done"
              ? "Count again"
              : "Count them"}
        </button>
      </p>
      {run.status === "error" ? (
        <p
          className="home__error"
          role="alert"
          data-testid="steward-pictures-error"
        >
          {run.message}
        </p>
      ) : null}
      {counting ? (
        <p
          className="home__muted"
          role="status"
          data-testid="steward-pictures-progress"
        >
          {shown === null
            ? "Starting…"
            : `${plural(shown.designsChecked, "design", "designs")} looked at so far.`}
        </p>
      ) : null}
      {run.status === "done" ? (
        <div data-testid="steward-pictures-result">
          <p role="status">
            <strong data-testid="steward-pictures-headline">
              {headline(run.total)}
            </strong>
          </p>
          <dl className="org-facts">
            <dt>Looked at</dt>
            <dd>
              {plural(run.total.pictures, "picture", "pictures")} in{" "}
              {plural(
                run.total.designsChecked - run.total.designsNotReadable,
                "design",
                "designs",
              )}
            </dd>
            {run.total.cannotClean > 0 ? (
              <>
                <dt>Cannot be cleaned</dt>
                <dd data-testid="steward-pictures-cannot">
                  {plural(run.total.cannotClean, "picture", "pictures")}. Fathom
                  would leave {run.total.cannotClean === 1 ? "it" : "them"} as{" "}
                  {run.total.cannotClean === 1 ? "it is" : "they are"}: the file
                  is cut short or in a form it will not keep.
                </dd>
              </>
            ) : null}
            {run.total.svgText > 0 ? (
              <>
                <dt>Old SVG files</dt>
                <dd data-testid="steward-pictures-svg">
                  {plural(run.total.svgText, "file", "files")} stored as text
                  before SVG was refused. Fathom only ever offers them as a
                  download and never shows them.
                </dd>
              </>
            ) : null}
            {run.total.noDraw > 0 ? (
              <>
                <dt>Where you cannot draw</dt>
                <dd data-testid="steward-pictures-nodraw">
                  {plural(run.total.noDraw, "picture", "pictures")} in designs
                  you cannot draw on, so you could not clean them.
                </dd>
              </>
            ) : null}
            {run.total.designsNotReadable > 0 ? (
              <>
                <dt>Not looked at</dt>
                <dd data-testid="steward-pictures-unread">
                  {plural(run.total.designsNotReadable, "design", "designs")}{" "}
                  you cannot read.
                </dd>
              </>
            ) : null}
            {run.total.unreadable > 0 ? (
              <>
                <dt>Would not open</dt>
                <dd data-testid="steward-pictures-unreadable">
                  {plural(run.total.unreadable, "file", "files")} could not be
                  opened.
                </dd>
              </>
            ) : null}
          </dl>
          <p className="org-field__hint">
            Cleaning the pictures that carry metadata is a separate step and is
            not built yet. A backup made before then still holds the old copies.
          </p>
        </div>
      ) : null}
    </section>
  );
}

export function PicturesPage({ organisationId }: { organisationId: string }) {
  const [run, setRun] = useState<Run>({ status: "idle" });
  const count = useCallback(() => {
    setRun({ status: "counting", soFar: null });
    countStoredPictures(organisationId, (soFar) =>
      setRun({ status: "counting", soFar }),
    )
      .then((total) => setRun({ status: "done", total }))
      .catch((e: unknown) =>
        setRun({ status: "error", message: describeError(e) }),
      );
  }, [organisationId]);
  return <PicturesView run={run} onCount={count} />;
}
