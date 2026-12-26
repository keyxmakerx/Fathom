# ADR-0117: A firmware version in a lesson's sample

**Status:** accepted 2026-12-26 by the director, for the maintenance-window lesson Key Maker approved (Sign-offs card
next-ideas-2026-12-26). Parent: ADR-0066 (lessons). Built in the same PR as the lesson.

## Context
The maintenance lesson needs a device that runs older firmware than the version chosen for it. Then
`fw.device.behind-chosen-version` fires, and the learner plans the upgrade in a window with the app's own
"Add firmware upgrade". That writes the upgrade's steps and its three checks (`useFirmware.planUpgrade`,
`buildUpgradePlan`). When the work is done, the learner types the new version as Running in the
device's Firmware section (`setRunningVersion`; the plan's last step, "Record <version> as running", says to),
and the Check clears.

The design already has every field this needs: `Device.platform`, `Device.os_version`,
`Device.firmware_target`, `MaintenancePlan.window_start` and `window_end`, and `FirmwareTarget`. So there's
no schema change. The gap is the sample format (`client/src/components/home/sampleNetwork.ts`), which
can't set a running or chosen version. No paste sets `os_version` either: no reader in `corpus/dict` binds
it.

## Decision
1. A sample device gains one optional field, `firmware: { platform, running, chosen? }`. It writes
   `Device.platform`, `Device.os_version` and `Device.firmware_target`. It's set per device, not as a
   `FirmwareTarget` per model, because lessons also run drawn as sketches, where a chassis has no model.
   `platform` must be in `schema/platforms.yaml`, so `version_older` can read the versions. The versions are
   made up, and the sample says so in its sources. The lesson leaves `chosen` out: the learner
   chooses it in the device's Firmware section, which makes the Check fire (a `change` step), and the
   upgrade then clears it (a second `change` step).
2. **No window field.** Writing the window is the lesson's point, so the learner types it on their own plan.
   A window fixed in a sample would also go stale against the clock.
3. **No image field, and no firmware bytes.** `FirmwareTarget.image` names a server image row, which a fresh
   sample copy can't own. `planUpgrade` already works with no image. A read step explains, in words, how a
   Steward uploads an image with its SHA-256 and how a device fetches it only during the window
   (ADR-0045 and the window-scoped delivery).
4. **No new step kind.** The existing `change` kind (`now: fires`, then `now: clears`) checks the work.
5. The sample loader refuses a `firmware` entry whose platform is unknown. A unit test pins that the
   Check fires on the built sample and clears once `os_version` equals `chosen`.

## Consequences
The change is a few lines in `sampleNetwork.ts`, plus a test. No server, schema or migration change.
Lessons stay on frozen copies (ADR-0066).
