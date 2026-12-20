# Changelog

Each release on [GitHub Releases](https://github.com/klimPaskov/hoi4-imagegen-mcp/releases) has the full notes, the binaries and their checksums. This file lists the main changes from 0.4.4 on.

## 1.0.1 (unreleased)

- The RunPod serverless route is removed (`comfy use remote`, `comfy setup`, `comfy test` on RunPod). Portraits on RunPod run on one Pod per batch with `comfy batch`, the route verified on real RunPod. A serverless endpoint that 1.0.0 recorded is still deleted by `comfy remove`.
- The browser page after the ChatGPT sign-in is a designed page, light and dark, with what to do next, and a failed or cancelled sign-in gets the same page with the reason and the next step.

## 1.0.0 (2026-12-19)

- New families: `ace_portrait`, `loading_screen`, `game_rule_icon`, `ideology_icon`, `texticon` and `equipment_archetype`, each measured on vanilla.
- Interface reskin: `hoi4.image_reskin` plans the game's window skin as one set of 25 `interface_skin` pieces at vanilla's sizes, and checks a made set for 9-slice borders and palette.
- Batches for a review page: every generation call takes a `batch` name. `hoi4.image_batch`, `hoi4.image_pick` and `hoi4.image_regenerate` read the manifest, record a pick and make a candidate again with a stated reason. An identical request is refused while the same one still runs (`duplicate_in_flight`).
- Review rules: the agent that made a picture cannot approve it (`review_not_independent`), and a style drift finding blocks an approval unless an override gives a reason (`review_style_drift`).
- Medal strips: medals install as vanilla's frame strips with their large twin (issue 35).
- `chroma_key` can also key enclosed key-colour regions, for hollow frames (issue 36).
- Upgrading on Windows: stop any 0.4.4 server before you start 1.0.0. While both run on one project, a 0.4.4 append can fail with "file in use" for the instant 1.0.0 removes the lock marker. Nothing is written by that append, so the ledger stays whole, and trying again works.
- For HOI4 Agentic Setup: `hoi4-imagegen status --json` reports the sign-in, pacing and any fallback, and `hoi4-imagegen fallback end --json` ends a rate-limit hold.
- 26 tools in all.
- ComfyUI on RunPod serverless (never verified on real RunPod, removed in 1.0.1): `comfy progress`, `comfy cancel` and `comfy remove`. The tool acts only on RunPod ids it created and recorded, so other programs on the same account are never touched. A refused call names the key permission it needs (`key_scope_missing`).
- ComfyUI route fixes: a local server is looked at only after `comfy use local`, `comfy stop` says it stops nothing on the local route, and `comfy test` prints a start line in text mode.
- `comfy batch check` and `comfy batch run`: portraits for a list on one RunPod Pod that is terminated at the end, with a dollar cap checked before the Pod is made, a watchdog inside the Pod, and recovery of a recorded Pod by the next command. The Pod starts from RunPod's own ComfyUI image, fetches the portrait workflow's RunPod archive (release v1.0.4, checked by its SHA-256) and runs its start command, which installs the nodes and workflows before ComfyUI starts and fetches the model files in the background. The run waits for the image's status file to end in `READY`, reads the workflows the image has on the Pod and takes the output files from ComfyUI's history.
- The Pod route is verified on real RunPod. On 18 and 19 December 2026 three clean runs in a row made 3 of 3 portraits each for about USD 0.04 to 0.05 per run, and each Pod was terminated and read back as gone by its id. A GPU out-of-memory between photo items was found and fixed by freeing ComfyUI's memory before each item. A public RunPod template, "HOI4 Portraits ComfyUI", runs the same workflows by hand.
- `comfy batch run` writes a contact sheet, `.hoi4-imagegen/batch/contact-sheet.png`, named in `sheet`: one row per portrait, at the same framing: for a photo the processed input, the restored stage and one final picture (one more per extra candidate, see below), and the final one alone for a text item. A failed sheet gives `sheet_error` and never fails the run.
- `comfy variant`: saved variants over the shipped portrait workflow, which is never edited. Edit by control name, reset to the defaults, name a variant per item or per run, and each portrait's result and the contact sheet name the variant and the seed.
- `comfy batch` renders one style candidate per photo item by default instead of three, because earlier versions downloaded only the first, so the other two were paid for and never seen. `--candidates 2|3` on `comfy batch run` and `check`, a `candidates` control in a variant and `"candidates"` on an item bring the others back: each is fetched as `<name>_candidate<N>.png`, listed in `files.candidates` with its seed and shown on the contact sheet as `final, seed <seed>`. The shipped workflow is never changed.
- The contact sheet is drawn in Noto Sans (SIL OFL 1.1) with anti-aliasing, replacing the 8x8 bitmap font. Text wraps by measured width, a header or label value is never split across lines, and a word wider than its column is cut with an ellipsis.
- `hoi4-imagegen config set|get setup-keychain` chooses whether the keys that HOI4 Agentic Setup saved are read (not verified on a Mac).

## 0.4.9 (2026-12-10)

- After a rate limit the route waits for the server's own retry time.
- A used-up plan window is told apart from a short rate limit.
- `end-rate-limit` ends a rate-limit hold by hand.

## 0.4.8 (2026-11-23)

- After a server sign-out, the MCP server opens the sign-in page once and waits up to an hour.

## 0.4.7 (2026-11-23)

- Ledger lock fix for mixed versions, ledger repair, and new concurrency rules.

## 0.4.6 (2026-11-23)

- Technology import canvas, raid `keep_colours`, and a vignette on a square import.

## 0.4.5 (2026-11-23)

- The ledger lock works with 0.3.x and 0.4.4 servers.

## 0.4.4 (2026-11-23)

- Exact float reads in the ledger (a false chain break), an operating-system append lock, and a refusal of a broken ledger tail.
