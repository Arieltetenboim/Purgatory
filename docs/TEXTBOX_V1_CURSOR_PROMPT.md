# PURGATORY — TextBox V1 implementation

Approved design. Implement a reusable single-line TextBox control, using the supplied art. Do not create or redesign graphics. This task is implementation, not art direction.

## How to run
- Cursor chat: NEW (independent component slice).
- Mode: Agent; model: Composer 2.5; effort Medium, High OFF, Fast OFF; Max / extended context OFF. Model availability verified in Cursor documentation; if unavailable report the actual menu rather than silently substitute.
- Work on `ui/textbox-v1` (prepared from DEV at `c7243c8`); fetch and verify its actual head. Do not merge DEV or master.
- Start with git status, branch, HEAD, and relevant local diff; preserve unrelated changes. Read applicable rules and current PHASE/relevant UI contracts. Do not reset or overwrite user changes.
- Initial scope: apps/client/src/ui_controls.rs, ui_debug.rs, frontend_ui.rs, frontend_runtime.rs, ui_v2.rs, Graphic/ui/asset_manifest.json, Graphic/ui/TEXTBOX_V1_ART.md. Search UiTextInput, UiTextNav, UiTextMetrics, UI_TEXT_INPUT_LIMIT, push_field_editor, text_input_owns_keyboard. Expand narrowly to direct input routing, existing settings/game UI, platform clipboard, renderer and asset loader only when needed.
- Acceptance: shared editor, three supplied skins, four input modes, debug showcase, frontend migration, keyboard ownership, proportional tests plus in-game visual evidence. See detailed gates below.
- Estimated usage/On-Demand equivalent cost: $0.40–0.90 if work stays local to the client and uses provided art; medium-low confidence because input-routing and frontend integration may require extra rounds. Actual incremental On-Demand charge may be zero or lower depending on included usage. No precise live spend assumed.
- Abort: at $0.90 observed usage or two investigation passes without new decision-relevant evidence, checkpoint (branch/commit, files, decisive evidence, tests, blocker) rather than repeat. If live spend is not visible use the no-progress trigger. Escalate only on demonstrated ownership conflicts, renderer constraints, input lifecycle or security issues. Do not weaken acceptance checks.

## Objective and contracts

Extend the existing UiTextInput rather than creating a parallel editing system. Existing caller-owned string and control-owned focus/caret/selection are the starting contract. Consolidate rendering/interaction only where necessary for actual reuse; keep the consuming screen as owner of domain validation and submission. One editing mechanism, three independent style profiles (UI, GAMEPLAY, SETTING) and four independent input modes (Text, Password, Integer, Decimal).

Use the 15 supplied skins and two icons in Graphic/ui/PNG and the already updated V2 asset manifest. Read Graphic/ui/TEXTBOX_V1_ART.md for names, dimensions, slice metadata, palette and state precedence. No new graphics, new UI kit, Photoshop work, AI art, or unrelated asset changes. No legacy atlas modifications. Use the existing V2 loader and rendering conventions. Do not resize bitmap corners; use nine-slice. Keep text and dynamic state overlays separate. Validate minimum sizes and hit geometry at supported scales; adapt nominal dimensions to existing layout only where required. Do not freeze art colors or positions in behavior tests.

Support configurable width/height, placeholder, length limit, numeric bounds, alignment, enabled/read-only state, validation state, optional password reveal control. Use existing conventions and only necessary types. Styles and modes are independent; avoid feature-specific copies.

## Editing and keyboard lifecycle

Preserve measured click caret, drag selection, Shift selection, arrow/Home/End, Ctrl+word navigation and Ctrl+A, clipping and horizontal scrolling. Extend shared control as necessary with double-click word select, Backspace/Delete, clipboard copy/paste/cut, undo/redo, caret blink, configurable length limit, focus traversal Tab/Shift+Tab, Enter commit intent and Escape cancellation restoring the pre-edit value. Use existing platform services; add a narrow platform adapter only if required. Handle paste and typed input via the same constraints; no control characters/newlines in single-line mode. Prevent destructive replacement on entirely rejected input. Maintain valid Unicode boundaries; verify actual supported font/renderer behavior and report IME or grapheme limitations rather than claim unsupported coverage. Do not impose a universal 32-character limit; consuming policy defines it.

Enter signals the caller, not an unconditional game action. Escape cancels only the edit, respecting modal routing. Define outside-click policy explicitly: end focus, preserve valid draft or let screen reject/restore invalid draft; no implicit transaction. Tab traversal is the screen's focus order. Ensure at most one active keyboard owner. Preserve modal ordering and existing input lifecycle.

While editing, consume relevant keyboard input before game controls and debug shortcuts, including key repeats. Release previously held gameplay inputs safely when focus enters and prevent stuck movement on exit; do not synthesize gameplay presses. Window close, screen change, disable and OS focus loss must release transient capture. Mouse capture and hit-testing must agree with scaled geometry and clipping.

## Input policies

- Text: free single-line text constrained by caller policy. Preserve frontend username and character-name validation and limits. Do not change authentication or character rules.
- Password: mask by default, including caret measurement, selection and scroll against the displayed representation. Reveal only on explicit optional toggle, re-mask when blur/screen close/disable/OS focus loss; toggle must not unexpectedly commit or lose edit state. Allow paste, block copy/cut of secret, never place raw secret into clipboard, logs, debug output, persistence or ordinary screenshots; avoid retaining secret in undo history or duplicate buffers where practical (disable password undo/redo if needed). Clear sensitive edit buffers when the owner closes the field. Do not send password over existing protocol or add authentication. Demonstrate only synthetic password in UI DEBUG.
- Integer: support digit input and optional negative sign if caller allows; permit transient empty/sign states during editing. Reject invalid insertion/paste; avoid overflow and validate caller-specific bounds at commit. Do not silently clamp or send transactions.
- Decimal: same draft/commit separation, one decimal separator (dot for V1 unless existing policy requires otherwise), optional sign, no exponent unless existing requirement, reject nonfinite values and overflow. Preserve valid partial drafts such as '-', '1.' during editing where allowed. Validate precision/range according to caller; avoid binary float for currency/domain-specific exact amounts. No purchasing or settings backend change.

Domain validity is separate from editor syntax. Empty value and invalid draft must be distinguishable; the owning screen decides whether a value can be submitted. Server validation remains authoritative for gameplay.

## Visual states and UI DEBUG

Normal, hover, focused, invalid, disabled, selection, read-only. Use supplied normal/hover/focused/invalid/disabled skins, dynamic overlays for selection, read-only and focused-invalid. Disabled controls do not capture input; read-only can select/copy non-secret content but cannot modify. Caret, selection and placeholder render within the same measured/clip region. Respect DPI and existing UI Scale; inspect normal and non-default scales.

Extend the existing Input page in UI DEBUG. Do not add another application or lab. Provide all three visual styles, all four modes (including masked password and reveal), multiple widths, long text, numeric bounds, invalid, disabled and read-only examples, and multiple focusable fields for Tab/Shift+Tab. Include a way to demonstrate commit/cancel without sending gameplay transactions. Use synthetic data. The showcase should expose state and behavior, not actual credentials.

## Production integration

Replace the separate frontend username and character-name editing path with the shared control, preserving existing layout intent and runtime action/validation contracts. Adapt rendering to supplied UI skin, retaining frontend visual consistency. Existing login uses a development allowlist, not password authentication; do not add a misleading active password form to production until authentication exists. Password V1 is demonstrated in UI DEBUG. Verify existing login and character creation through their actual flows and keep the character-name validation and protocol intact.

GAMEPLAY and SETTING must be ready as reusable controls and shown in UI DEBUG. Wire them to actual existing text fields only if a direct suitable consumer exists and migration stays within this slice; do not build merchant, trade, chat or new settings functionality. No server/protocol/storage/PHASE changes or unrelated refactoring.

## Verification and completion

Start with existing editor tests and meaningful new regression tests (synthetic fixtures):
- selection/edit/replace, configurable limits, clipping/caret scrolling, Unicode boundary safety, clipboard and undo/redo;
- focus transfer, Tab order, commit/cancel, disabled/read-only, stale focus on window close, gameplay hotkey suppression and held-input cleanup;
- masked caret/selection geometry, safe reveal/re-mask, no secret copy/cut or persistence, paste;
- integer/decimal invalid/partial/overflow/bounds handling, no invalid submission;
- existing frontend login and name-validation regression, asset-manifest load and PNG dimension validation.

Run closest relevant tests first, then affected client crate checks/test/format/lint using repository-approved gates, with broader checks only for concrete cross-boundary risk or required policy. Record exact commands and outcomes. Do not pin incidental art values in behavior tests.

Launch actual client and inspect UI DEBUG with supplied textures at default and at least one non-default UI scale. Inspect text legibility, clipping, focus/error state, scaling, keyboard routing and password controls. Capture screenshots of the showcase and frontend migration using synthetic text only. Exercise login and character creation where the environment permits. If runtime launch or graphical capture is unavailable, report it as unverified and do not claim visual acceptance or GREEN.

Stop once acceptance passes; do not expand to unrelated refactors or features. Commit and push task changes to the existing branch `ui/textbox-v1`; do not merge. Preserve supplied graphics unless reporting a concrete blocker, and do not modify unrelated user work. Report root cause/starting gap, changed paths and behavior, tests passed/skipped/blocked, visual evidence, remaining risk, branch and pushed commit.
