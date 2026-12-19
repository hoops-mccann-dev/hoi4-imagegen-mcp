# How-to: sign in, make a first image, fix problems

[Documentation index](../README.md#documentation)

This is the short practical guide. The [reference](reference.md) has the full details and the [README](../README.md) is the short tour.

## Contents

* [1. Sign in (ChatGPT login)](#1-sign-in-chatgpt-login)
* [2. Check the setup](#2-check-the-setup)
* [3. Make a first image](#3-make-a-first-image)
* [4. Fix problems](#4-fix-problems)
* [5. Make a style pack for a mod with its own look](#5-make-a-style-pack-for-a-mod-with-its-own-look)
* [6. Review a batch of pictures on a page](#6-review-a-batch-of-pictures-on-a-page)
* [7. Before you publish a mod](#7-before-you-publish-a-mod)
* [8. ComfyUI, local or RunPod](#8-comfyui-local-or-runpod)

## 1. Sign in (ChatGPT login)

Skip this if you use an API key instead (`OPENAI_API_KEY`, `GEMINI_API_KEY`, `FAL_KEY`, or a ComfyUI endpoint).

```
hoi4-imagegen login
```

1. The risk note is printed. It says the route uses your own ChatGPT plan through a backend OpenAI does not document for other tools, that it can stop working without notice, and that heavy use counts against your plan. There is nothing to type: signing in accepts it.
2. Your browser opens OpenAI's sign-in page. If it does not, open the address that is printed. Your password goes only into OpenAI's page.
3. The tokens are saved where only your user account can read them: Windows Credential Manager, a private file in `~/Library/Application Support/hoi4-imagegen/chatgpt-login/` on macOS, or the Linux Secret Service. A Linux machine without a keyring uses a private file in `~/.local/share/hoi4-imagegen/chatgpt-login/`. On a Mac that signed in with 0.3.x, sign in once more after updating.

Other commands:

* `hoi4-imagegen login-status` shows whether you are signed in, the account and the plan.
* `hoi4-imagegen logout` removes the tokens.
* `hoi4-imagegen login-risk-note` prints the note only.
* An agent, or HOI4 Agentic Setup, can call the MCP tool `hoi4.image_login` instead. It opens the same browser sign-in with no terminal.

Once you are signed in, the ChatGPT login is the default provider for this machine. A plan that names a provider uses that one instead.

## 2. Check the setup

```
hoi4-imagegen --project-root path/to/your/mod doctor
```

`doctor` lists the providers (a key is reported as present or not, never shown), the game folder, the profile source and the ledger. The same data comes from the `hoi4.image_status` tool.

## 3. Make a first image

The example is one focus icon. An AI client calls the tools below. Each is also available on the command line as `hoi4-imagegen call <tool> '<json>'`.

1. **Find the family.** `hoi4.image_families { "family": "focus" }` shows the group (`icon`, so the tool is `hoi4.image_icon`), the canvas (100x88 unless the mod overrides it), the checks, the review questions and the style references it would use.

2. **Plan, for free.**

   ```json
   hoi4.image_icon {
     "family": "focus",
     "feature_slug": "iron_pact",
     "asset": "steel_gate",
     "brief": "A heavy steel gate in a mountain pass, dramatic side light, painted style"
   }
   ```

   The reply is a plan: the prompt, the style references with their tier and reason, the provider and model, the cost estimate with its basis, the output paths and a `plan_id`. Read it. Nothing has been spent yet.

   The style references depend on the brief. They come from the family's sub-family the brief points to (here none matches, so the whole focus family), leave out nation-specific art such as `focus_JAP_*` unless the brief names that country, and mix files whose names match the brief's theme with style-typical ones. The same brief always gets the same set. To pick the kind yourself, add `"subfamily": "army"` (`hoi4.image_families` lists each family's sub-families). To use only your own style images, pass them as `references` with the role `style_anchor`: they replace every automatic reference. Add `"style_mode": "add"` to keep the automatic ones beside them.

3. **Approve.** Send the same request again with approval, or run the stored plan.

   ```json
   hoi4.image_icon { ...the same request..., "approve": true, "idempotency_key": "iron_pact-steel_gate-1" }
   ```

   or `hoi4.image_generate { "plan_id": "...", "idempotency_key": "iron_pact-steel_gate-1" }`. The result is a candidate with the id `iron_pact.steel_gate-v1`. Repeating the same key returns the stored candidate and does not pay again.

4. **Process.** `hoi4.image_process { "candidate_id": "iron_pact.steel_gate-v1" }` runs the family's own chain and returns `iron_pact.steel_gate-v1-p1`. If the background is one flat colour, you may add a pre-step: `"pre_steps": [{"op": "chroma_key", "key": [0, 255, 0]}]`. Only `chroma_key`, `crop_to_aspect`, `defringe` and `trim_to_subject` are allowed.

5. **Validate.** `hoi4.image_validate { "targets": ["iron_pact.steel_gate-v1-p1"] }`. Fix any error and validate again. A pass means the geometry is right. It does not say the art is good.

6. **Preview.** `hoi4.image_preview { "target": "iron_pact.steel_gate-v1-p1" }`. Look at the native-size panel first. Icons are judged at the size the game shows them. Then look at the second sheet, the candidate beside the family's vanilla references, and at `vanilla_check` in the reply. The review needs this preview, and the installed game for the vanilla references.

7. **Review.**

   ```json
   hoi4.image_review {
     "target": "iron_pact.steel_gate-v1-p1",
     "verdict": "approved",
     "reviewer": "claude",
     "answers": {
       "vanilla_form": true, "vanilla_medium": true, "vanilla_framing": true,
       "readable_at_native_size": true, "no_text_or_watermark": true, "period_and_theme_fit": true,
       "shows_brief_subject": true
     }
   }
   ```

   The icon group has the seven questions above. The first six are asked against the vanilla references beside the candidate, and `shows_brief_subject` against the brief, which the reply quotes. Answer them honestly: `true` only when the side-by-side sheet shows the same form, medium and framing. `hoi4.image_families` lists the questions of every group. An approval needs every answer true, a preview of this exact file with the vanilla sheet, and the measured vanilla-match check to pass. The review runs that check itself. When it fails, the reply (`review_vanilla_mismatch`) names each measured feature outside vanilla's range, for example `subject_span 0.95 (vanilla 0.32..0.92, median 0.62)`. Fix the art or ask for another round. A mod with a deliberate style of its own may approve with `"override_vanilla_check": true` and an `"override_reason"`, and both are recorded. An agent may approve, and its name is recorded. The reply carries an `approval_id`. If the art is not good enough, use `"verdict": "changes_requested"` with notes, then `hoi4.image_edit { "candidate_id": "iron_pact.steel_gate-v1", "instruction": "...", "idempotency_key": "..." }` and process the new candidate.

8. **Install.** `hoi4.image_install { "target": "iron_pact.steel_gate-v1-p1", "approval_id": "apr-..." }`. This writes `gfx/interface/goals/iron_pact/focus_steel_gate.dds` and puts the sprite and its `_shine` entry into `docs/assets/iron_pact/gfx_handoff.md`. Add `"mode": "register"` to insert them into the mod's `.gfx` file instead.

Install says "installed", not "verified in game". Start the game yourself to check how the icon looks.

### Writing the brief

The family's rules already describe vanilla's form, so the brief only names the subject. A few families need the subject chosen with their form in mind:

* **Landmark buildings** (`building`). Keep the building compact and centred, at most about four times as wide as it is tall. Vanilla's widest landmark frame is 4.0 to 1, and the vanilla-match review refuses a wider strip. For a long subject such as a dam, a wall, a grain elevator or a palace, ask for it foreshortened, seen from an angle, or as its central part, for example "the central spillway section of the dam, seen at an angle". The tool already centres the building's box in the frame, but it cannot make a wide subject narrower without cutting its walls off, so the brief has to.
* **Small icons** (a side of 40 px or less: decision, decision category icon, state modifier, raid, commander and personal traits). Name one bold object, not a scene: "a stick of dynamite", not "commandos in a dinghy". Avoid subjects that are thin lines (rails, wires, a bridge's arches) or groups of small figures. `GFX-SMALL-DETAIL` warns when the result is mostly thin lines.
* **Agency upgrades** (`agency_upgrade`). Name one close-up, such as hands at a cipher machine, not a room full of objects. The tool cuts the round vignette and mutes the colours itself.
* **MIO traits** (`mio_trait`). Name one plain object or symbol, such as a wrench or a shield. A detailed machine comes out as a dark painting, not vanilla's light, flat glyph.
* **Portraits.** Leave the background out of the brief: each portrait family's rule already names its own vanilla backdrop, pale cream-grey for leaders and commanders, pale blue-grey for scientists and dark warm charcoal with a soft spotlight behind the figure for operatives. Describe a background only for a council or otherwise unusual portrait. `GFX-PORTRAIT-BACKDROP` warns when the backdrop is another family's.

## 4. Fix problems

### Sign-in and provider

| What you see | What it means and what to do |
|---|---|
| `not signed in: run hoi4-imagegen login` | There are no stored tokens. Run `hoi4-imagegen login`, or use another provider |
| `the backend rejected the token (401): sign in again`, or the access token expired with no refresh token | The sign-in is no longer valid. Run `hoi4-imagegen login` again |
| `rate limited by the ChatGPT plan (429)` | The server asked the route to wait. Nothing more is sent from your machine until the time in `resets_at` (`retry_after_secs` seconds), and the budget is halved. Wait that long, then retry with the same `idempotency_key`. Signing in again does not help |
| `ChatGPT plan limit reached` or `ChatGPT weekly limit reached` | A usage window of your plan is used up. Every request waits until the reset the message names. Wait, run `hoi4-imagegen end-rate-limit` to try sooner, or use an API provider |
| `warning: a 429 ... halved the ChatGPT-login budget` | Nothing to do: the budget widens again by one step after each clean 10 minutes |
| `already signed in. The route is held until ...` | `hoi4-imagegen login` opened no page because a wait is not a sign-out. Wait until the time it names. `--force` signs in again on purpose |
| `the ChatGPT-login budget ... is used up; the next request may start at ...` | The machine's budget of requests per 10 minutes is full. Call again at the time it names |
| `warning: the ChatGPT-login route dropped to one request at a time` | The backend twice could not verify model access. It goes back to several at a time on its own, at the time the warning names |
| `every ChatGPT-login slot on this machine is in use` | Other hoi4-imagegen requests used every slot for 10 minutes. Try again shortly. `HOI4_IMAGEGEN_CHATGPT_CONCURRENCY` (1 to 8, default 8, the budget starts at 3) caps how many requests may run at once |
| `the provider's safety system refused this image` (a moderation block) | The brief or a reference was refused. Change the brief or the references and plan again. |
| The backend ran another model, another effort, or did not say what it ran | The image was refused and not used. The route accepts only `gpt-6-luna`, at the effort it asked for (or the backend's default after the named efforts were refused). Retry later. If it keeps happening, the backend may have changed, so report it |
| A plan that names a different model for the ChatGPT login | Refused at plan time. Leave `model` out |
| The image looks low quality or has an odd size | The route cannot force image quality. The backend's image tool chooses quality and size. Regenerate, or use an API provider where you set `quality` |
| `retry class reconcile_first` after an error | A call may have gone through. Run `hoi4.image_cancel` with `reconcile: true` before retrying |
| `uncertain_previous_attempt` for an idempotency key | An earlier attempt with that key was cut off and may have been charged. Check the provider's usage page, then retire the key with `hoi4.image_cancel` and `{idempotency_key, abandon: true}`, or use a new key. The ledger records the abandonment |
| The ChatGPT route keeps failing | `doctor` shows the route's recorded state without making a request: a revoked sign-in, how many requests may run at once and any hold, climb or fall back to fewer, the reasoning efforts the backend refused and when they are tried again, the last request and any rate-limit wait |
| A provider is missing from `doctor` | For an API provider, the key variable is not set and Setup's credential store has none (on macOS Setup's store is not read unless `HOI4_IMAGEGEN_SETUP_KEYCHAIN=1`). Set the variable in the environment that starts your AI client |

### Processing and validation

| What you see | What to do |
|---|---|
| `no_transparency_in_source` | The provider returned an opaque picture and the family needs transparency. Regenerate. A `chroma_key` pre-step works only when the background is one flat colour. The tool never invents transparency |
| `unit_art_holds_more_than_the_glyph` when processing a counter or division emblem, or `GFX-UNIT-GLYPH-SHAPE` when validating one | The art holds more than the unit's glyph, usually the model's own NATO box or a second element drawn beside the vehicle. Fitted into the glyph box it would shrink to a thin sliver. Regenerate with a prompt that asks for only the unit's glyph, one centred object and no frame or box (the tool draws the NATO box itself), then process again. Do not install the sliver |
| `GFX-FAMILY-MISMATCH` | The image has the size of another family. Use the right group tool and family, or import art of the correct size |
| `GFX-FAMILY-REUSE` | These pixels are already installed for another family. Make a new image |
| Template missing for an advisor card, achievement or portrait | These chains need the mod's copy of the asset skill inside the project. The message lists the paths searched. Copy the skill's `assets/` and `tools/models/` folders into `.claude/skills/<skill>/`, or point `[templates] dir` and `face_model` in `.hoi4-imagegen/config.toml` at them |
| The canvas is not what you expected | Run `hoi4.image_families { "family": "..." }`. The size is the vanilla default unless the mod's `.tools/gfx/profiles.json` or `[profiles.<family>]` overrides it. Fix the override or the file. `hoi4-imagegen calibrate` compares the table with the game |
| `chain_steps_empty` or `chain_step_not_allowed` | Only four pre-steps are accepted, and an empty list is refused. Leave `pre_steps` out for none |
| `GFX-STYLE-DRIFT` | A warning in validation, and the review refuses to approve while it stands (`review_style_drift`). The art is far from the family's style. Look at the preview next to the references and regenerate, or approve a deliberate style with `override_vanilla_check` and an `override_reason` |
| `GFX-NEAR-DUPLICATE` | A warning only. The frame and composition nearly repeat an earlier output of the family, which the message names. Plan again with a different brief or `subfamily`, or edit the frame |
| `GFX-VARIANTS-UNIFORM` | A warning only, and a prompt to review rather than a verdict on one flag. A country with a base flag `TAG` and two or more variants `TAG_suffix` is flagged when every variant keeps at least 70% of the base flag's edge structure at 82x52, mirrored or not: the same design with colours or marks added for every variant. A single close variant, such as an emblem added to a kept national flag, is not flagged. A variant is designed for how the country would really present itself under that government or path, often as a complete reimagining and sometimes as a small fitting change. |
| Install refuses | The gate names the reason: validation missing or stale, no approving review of this exact file, or a hash that changed. Validate and review again |
| `review_vanilla_mismatch` | The file does not measure like the family's vanilla art. The message lists each feature outside vanilla's range. Compare it with the vanilla side-by-side sheet and fix the art or its processing. Override only for a deliberate mod style |
| `pack_reference_changed` or `pack_reference_missing` | A style pack's reference file changed or is gone since the pack was saved. Restore it, or save the pack again (`pack_save`, or `pack import --replace`) to pin the new file |
| `review_needs_vanilla_preview` or `review_needs_vanilla_check` | The preview did not show the vanilla references, or the check cannot run. Usually the installed game was not found: set `HOI4_GAME_DIR`, preview again and review. Families without vanilla art (`gui_texture`, `super_event`, the animations) need an override |
| A building has one frame | Frame 2 is the ruined state. Make it with `hoi4.image_edit` on the first candidate and pass it as `second_frame_candidate` to `hoi4.image_process` |
| `review_vanilla_mismatch` on a building with `subject_aspect` above vanilla's range | The landmark is wider than any vanilla one. Plan again with a brief that shows it foreshortened, from an angle or as its central part (see [Writing the brief](#writing-the-brief)) |
| `GFX-SMALL-DETAIL` | A warning only. The small icon is mostly thin lines or small parts and may not read at native size. Look at the native-size preview, and if it does not read, plan again with one bold object |
| `GFX-PORTRAIT-BACKDROP` | A warning in validation, and the review refuses to approve while it stands (`review_portrait_backdrop`). The portrait's backdrop is far from its family's vanilla backdrop, often another portrait family's. Plan again without a background in the brief. A council or otherwise unusual portrait is approved with `override_vanilla_check` and an `override_reason` |

### Windows and keychain

* A path with `..`, a drive letter, a UNC share, a stream (`:`), a device name such as `CON`, or a symlink out of the project is refused. Use project-relative paths.
* The tokens are split over several Credential Manager entries named `hoi4-imagegen.chatgpt-login` because of Windows' size limit. `logout` removes them all.
* On Linux without a running keyring, the tool uses a private file instead. Install a Secret Service (GNOME Keyring or KWallet) if you want the keychain.
* On macOS the sign-in is a private file, so the MCP server never asks for the Keychain password. `HOI4_IMAGEGEN_CHATGPT_STORE=keychain` brings the Keychain back, with its password dialog on each start of `hoi4-imagegen-mcp`.
* Sign-in uses port 1455 on `127.0.0.1`. If another program holds that port, close it and try again.
* The browser does not open on a remote or headless machine. Open the printed address on a machine that can reach it, or use an API key.
* macOS and Windows may warn that the binary is unsigned. Verify it with `SHA256SUMS` and `gh attestation verify`, then allow it.

### Where things are

* Project state is in `.hoi4-imagegen/`: `config.toml`, `styles/`, style packs in `packs/`, plans, `ledger.jsonl` and records. The ledger is an append-only list of every reference, setting, hash, reviewer and output. `hoi4.image_ledger` reads it.
* Working files are in `docs/assets/<feature>/`: source, processed images, prompts, contact sheets and `gfx_handoff.md`.
* The server writes no log file. Its standard error carries messages for a person, and your AI client shows them in its MCP log.
* `HOI4_IMAGEGEN_CHATGPT_CONCURRENCY` sets how many ChatGPT-login requests run at once on the machine (default 11, and a number above 11 needs a confirmation, see docs/chatgpt-login.md). `hoi4-imagegen reset-concurrency` clears the learned limit that sign-outs by the server set, and `hoi4-imagegen end-rate-limit` ends the hold and the climb after a rate limit. The slot locks and `route-state.json` are in your user data folder, next to the sign-in.
* `HOI4_IMAGEGEN_RECORD_RESPONSES=<folder>` saves each raw ChatGPT-backend response. Use it only to make a fixture, and read the files before sharing them.
* Your sign-in and risk-note record are in your user data folder, never in the project.

## 5. Make a style pack for a mod with its own look

A style pack gives every family the mod restyles its own references, look line, form, canvas and processing (see [style packs](reference.md#style-packs)). One command builds it from the mod's own art. The examples use The Fire Rises (TFR), whose interface is built from modern news photography, and The New Order (TNO), whose interface is a teal terminal.

### The quick way: derive the pack from the mod

1. **Derive it.** Point the command at the mod folder (the one that holds `gfx/`). Leave out `--from-mod` to use the mod you are working in.

   ```
   hoi4-imagegen --project-root path/to/your-mod pack derive tfr --from-mod "path/to/The Fire Rises"
   ```

   An agent calls `hoi4.image_references` with `{"action": "pack_derive", "name": "tfr", "from_mod": "path/to/The Fire Rises"}`.

   For each family it covers, the command:

   * reads the family's folder in the mod (`gfx/interface/goals` for focus icons and so on), leaving out files named as placeholders, interface parts (backgrounds, frames, progress bars) and other families (advisor portraits in the ideas folder),
   * finds the mod's own canvas, the most common size among its files (TFR's focus icons are 170x150, vanilla's 100x88),
   * drops near-copies of vanilla (within 12 dHash bits of any vanilla file of the family), exact duplicates and blank files,
   * ranks the rest by how far they are from vanilla's style and how typical they are of the mod,
   * picks 8 that differ from each other (one from each style cluster first, at most two from one country folder),
   * writes a draft look line and the processing switches the measurements call for, with a draft form line where a switch needs one,
   * and skips a family with too few files, or whose art is mostly vanilla's, saying why.

   The references are copied into your mod as PNG under `.hoi4-imagegen/packs/<name>/` and pinned. `derive.json` beside `pack.toml` records every figure, pick and alternate. The first run reads the game's art and the mod's, and can take ten minutes or more. Later runs reuse the measurements kept in your cache folder and take seconds.

2. **Review the contact sheets.** The reply names a sheet per family (`families.<family>.sheet`). They show vanilla art, so they are written to your cache folder, never into the mod. The grey row is vanilla, the yellow row the picks (numbered from 1) and the blue rows the alternates (numbered from 1, written `a1`, `a2` and so on).

   This step needs a person or an agent looking at the pictures, because a measurement cannot see what they show. Swap out any pick that shows:

   * an extremist symbol or flag (swastikas, SS insignia, jihadist flags),
   * a recognisable real person,
   * a placeholder, or a near-duplicate of another pick,
   * art that belongs to another family.

3. **Swap and rebuild.** Name the swaps and run the command again with `--replace`. The run repeats exactly, so the numbers on the sheet stay the same.

   ```
   hoi4-imagegen --project-root path/to/your-mod pack derive tfr --from-mod "path/to/The Fire Rises" --replace --swap focus:3=a2 --swap decision:5=a1 --drop leader_portrait:4
   ```

   `focus:3=a2` puts alternate 2 in place of pick 3. `focus:3=gfx/interface/goals/GER/x.dds` takes a file by its path in the mod. `--drop` leaves a pick out. `--families focus,decision` derives only those families and keeps the rest of the pack. `--picks 12` takes more references per family (at most 16). Agents pass `swap`, `drop`, `families`, `picks` and `replace` to `pack_derive`.

4. **Read the look lines.** Each family's `look` is a draft from the measurements, for example `saturated colour led by red and azure, a cut-out subject on a transparent background, square 170x150 shape`. It names colour, brightness, coverage, texture and shape, and since 0.4.0 the finish: a soft glow or a dark drop shadow around a cut-out, a thin white or black frame, and a dark vignette with its colour. It does not name the subject matter or the medium. Add what the sheet shows in `pack.toml`, for TFR's focus icons "cut-out modern news photo collage with flags".

5. **Check and use it.** `hoi4-imagegen pack validate tfr` checks the hashes and switches and how well each family's references agree. Then name the pack in a plan (`"style_pack": "tfr"`, or `--style-pack tfr`), or make it the project default:

   ```toml
   [defaults]
   style_pack = "tfr"
   ```

   Read `style_pack` in the plan: the entry that applied, the references sent and the switches. Families the pack does not cover keep the vanilla look. `"style_pack": "none"` plans one asset without the default.

6. **Review against the pack.** The preview shows the pack's references beside the candidate, and the review measures the file against them (`reference_set` in the reply). Flat references get a range at least one shade wide in each colour feature, and unit art is not failed on its middle-value share (see [the review with a pack](reference.md#the-review-with-a-pack)).

If you change a reference file, save the pack again to pin it: a plan refuses a changed file. Pack references are another mod's art when you derive from another mod: keep them in your mod's working folder, and do not publish them beyond what that mod's own terms allow.

### The manual way: pick the references yourself

Use this when the mod keeps its art in folders the command does not read, or when you want full control.

1. **Pick the references.** Gather about 8 images per family from the mod's own files, the ones that show its look best and are not near-copies of vanilla. Put them in a folder with one sub-folder per family id:

   ```
   my-refs/
     gallery-plan.json          optional: {"families": {"decision": {"look": "..."}, ...}}
     decision/
       references.json          optional: {"references": [{"ref": "a.png", "tno_path": "gfx/..."}]}
       look.txt                 optional: one line, the look
       a.png  b.png  ...
     gui_texture/
       references.json          {"references": [{"ref": "p1.png", "texture_kind": "panel"}, ...]}
       p1.png ...
   ```

   Without `references.json` every image in the folder is used (a `contact-sheet.png` is skipped). The look comes from `look.txt`, else `references.json`, else `gallery-plan.json`. `--top-family focus` takes the images a top-level `manifest.json` lists as focus references.

2. **Import it into the mod.** The images are copied into the mod under `.hoi4-imagegen/packs/<name>/` and pinned by SHA-256. The folder itself is only read.

   ```
   hoi4-imagegen --project-root path/to/mod pack import tno --from path/to/my-refs --top-family focus
   ```

   The reply lists each family, the warnings and a first validation. Its `suggested_canvas` lines name families whose references are another size than the family's canvas, for example `report_event: 6 of 8 references are 175x204`.

3. **Set what differs from vanilla.** Edit `.hoi4-imagegen/packs/tno/pack.toml` (or save the pack with `hoi4.image_references` `pack_save`). Add a `canvas` where the mod's art has its own size, `form` lines where the mod's form differs, and the processing switches the mod needs. For TNO:

   ```toml
   [families.report_event]
   canvas = [175, 204]
   form = ["A black and white photograph on a white paper print, slightly tilted, on a transparent background, filling a {w}x{h} upright frame."]
   processing = { upright_print = true }

   [families.news_event]
   canvas = [161, 420]

   [families.counter_large]
   form = ["One flat teal unit glyph seen from the side, filled, on a transparent background, with no box and no shading. Naval units in salmon red."]
   processing = { keep_colours = true, crisp = true }

   [families.technology]
   canvas = [239, 117]
   form = ["A blueprint panel that fills the whole {w}x{h} canvas: the equipment drawn in thin teal lines on dark navy, with its name in small teal capitals at the top left and thin guide lines."]
   processing = { fill_canvas = true, crisp = true }

   [families.decision]
   processing = { crisp = true }

   [families.commander_trait]
   processing = { crisp = true }
   ```

   Keep the keys that are already in each family's table (`look` and the `references` list) and add these to it. A mod whose news strips are colour photographs, such as TFR, adds `processing = { in_colour = true }` and a form line to `news_event`, because the vanilla chain greys news pictures.

   With `keep_colours` and the family's references in the pack, counters and division emblems also get the references' look by default (since 0.3.6): the glyph is scaled to the references' glyph size, its colours are snapped to the palette measured on them (`snap_palette`) and their soft edge glow is drawn (`edge_glow`). A colour the references do not have, such as TNO's salmon for naval units, is kept. Set `snap_palette = false` or `edge_glow = false` in `processing` to turn either off, for example when the references mix several house colours you do not want a glyph pulled to. The process reply lists the `palette_snap` and `edge_glow` steps with the palette, the glow and the reference hashes.

4. **Check and use it** as in steps 5 and 6 of the quick way. Counters processed with 0.3.5 have recipe `kept_unit_art` v1: process their source candidate again to get the palette and the glow, since validation asks for v2.

## 6. Review a batch of pictures on a page

Give every call of one round the same `batch` name, for example `"batch": "gate_set"` on `hoi4.image_icon` (CLI: `hoi4-imagegen plan --batch gate_set ...` and `hoi4-imagegen generate --batch gate_set ...`). The tool keeps `.hoi4-imagegen/batches/gate_set.json` up to date after every step, with each candidate, its status and the vanilla references.

1. Make two or three candidates per asset (call the group tool or `hoi4.image_generate` again with a new `idempotency_key`).
2. Process, validate and preview the candidates as usual. Each step shows in the manifest.
3. A review page shows each candidate beside its vanilla references and writes `gate_set.picks.json` with the picks and the regenerations. Apply it with `hoi4-imagegen batch gate_set --apply-picks`.
4. A pick returns the next steps and approves nothing. Run the review for the picked candidate yourself, with a verdict of its own, then install it.
5. For a candidate that is not right, `hoi4.image_regenerate` with a reason (`hoi4-imagegen call hoi4.image_regenerate '{"candidate_id": "...", "reason": "the banner is too pale", "idempotency_key": "..."}'`). The reason goes into the brief as a correction, and the manifest keeps it.

`hoi4-imagegen batch` lists the batches, and `hoi4-imagegen batch gate_set` shows one. If a call is refused with `duplicate_in_flight`, the same request is still running: wait for it instead of paying twice.

## 7. Before you publish a mod

* Disclose that AI-generated art was used. The ledger has provider, model, date and prompt for every asset.
* Do not make likenesses of real people without thinking about personal rights. Prefer stylised or fictional portraits. Portrait and advisor prompts ask for an invented person who resembles no real historical figure, because the ChatGPT backend refuses a brief it reads as a likeness, such as a nation's president in the 1930s.
* Read [rules and terms](rules-and-terms.md).

## 8. ComfyUI, local or RunPod

There are three ComfyUI routes.

* `comfy batch` makes portraits on a RunPod Pod. It is verified on real RunPod. See [Portraits for a whole list](#portraits-for-a-whole-list).
* A ComfyUI server of your own runs the workflow templates after you pick it with `comfy use local`. The tool never looks for one and never chooses one on its own.
* RunPod serverless runs the workflow templates on a serverless endpoint. It is not verified on real RunPod and will be removed in 1.0.1.

The tools see one provider, `comfyui`, on every route. A RunPod failure is reported with its reason and never falls back to a local server.

**Spend cap.** RunPod work may cost USD 1.00 in total by default. Change it with `hoi4-imagegen comfy cap <usd>`, or with the variable `HOI4_IMAGEGEN_RUNPOD_MAX_USD`, which wins. `comfy batch run --max-usd` sets the cap for one run. Before paid work the tool adds its worst case to what it has already spent. It refuses with `spend_cap_reached` when the sum passes the cap. When a job ends, its worst case is replaced by the cost from the times RunPod reports. Requests go to RunPod with the header `Authorization: Bearer <key>`.

### Your RunPod key

1. No RunPod account yet? Open one through [a referral link](https://runpod.io/?ref=9t44ghaf). Then make an API key on RunPod's [key page](https://console.runpod.io/user/settings). The key needs these permissions: pods read and write, serverless read and write, catalogue read and templates read. A call that RunPod refuses for a missing permission fails with `key_scope_missing`, and the message names the permission.
2. Paste the key in HOI4 Agentic Setup (it is kept as `runpod_api_key`), or set `RUNPOD_API_KEY`. The key is sent only to `api.runpod.ai` and `api.runpod.io`, over https, and is never printed or written to a file.

### Portraits for a whole list

`comfy batch` makes the portraits of a list on one Pod and terminates the Pod at the end. It needs only the key from "Your RunPod key". It needs no `comfy use remote` and no `comfy setup`. It has run on real RunPod: on 18 and 19 December 2026 several runs in a row made 3 of 3 portraits each for about USD 0.04 to 0.05 per run, and each Pod was terminated and read back as gone by its id. Every answer says `"verified_on_real_runpod": true`.

The portraits are made with FLUX.2 Klein, which is under the FLUX Non-Commercial License. Check that it fits your use before you publish a mod with its pictures.

1. Try it cheaply first: `hoi4-imagegen comfy batch run --example` makes the workflow's example picture in a temporary folder, with a cap of USD 0.25.
2. Write the list as described in [the reference](reference.md#comfy-batch-portraits-for-a-list-on-one-pod). A small one, with one photo and one portrait from text:

   ```json
   {
     "schema": 1,
     "workflow": "comfyui-hoi4-portraits@v1.0.4",
     "items": [
       {"id": "marshal", "mode": "source", "source": "src/marshal.jpg", "name": "marshal", "out": "gfx/leaders/XXX", "role": "army"},
       {"id": "envoy", "mode": "text_to_image", "prompt": "hoi4_portrait style, a grey-haired envoy in a dark suit", "seed": 42, "name": "envoy", "out": "gfx/leaders/XXX", "role": "advisor"}
     ]
   }
   ```

3. `hoi4-imagegen comfy batch check portraits.json` reads every item and prices the run. It spends nothing.
4. `hoi4-imagegen comfy batch run portraits.json --max-usd 1.00 --max-minutes 60` runs it. The Pod bills by the second until it is terminated, and the tool terminates it at the end. `hoi4-imagegen comfy progress` shows the stage and the dollars so far, and `hoi4-imagegen comfy cancel` ends the Pod early.
5. Every run that renders at least one item also writes a contact sheet to `.hoi4-imagegen/batch/contact-sheet.png`, and the answer names it in `sheet`. It has one row per item with its name, variant, seed, mode, role, render time, prompt and any error. A photo row shows the processed input, the restored stage and then one final portrait per style candidate, each captioned `final, seed <seed>` (one candidate unless you ask for more, see below). A text row shows only the final one. The text is Noto Sans, drawn anti-aliased, and a header or label value is never split across two lines. A picture that is missing is an outlined empty box that says why. If the sheet cannot be written, `sheet` is null and `sheet_error` says why, and the run does not fail.

### RunPod serverless (not verified, removed in 1.0.1)

**The serverless route is built from RunPod's documentation. It is not verified on real RunPod.** Every answer of its commands (`comfy use remote`, `setup`, `test`, `status`, `progress`, `cancel`, `stop` and `remove`) says so with `"verified_on_real_runpod": false`. The serverless answers in the tests are synthetic, written from the documentation, except three read-only list answers that were recorded on 17 December and are marked so in the tests. Set up the key as in "Your RunPod key" first.

1. `hoi4-imagegen comfy use remote`.
2. `hoi4-imagegen comfy setup` makes a serverless endpoint from the `runpod/worker-comfyui` image that carries the template's model. The endpoint keeps no worker running (minimum 0, at most 1) and stops an idle worker after 5 seconds. Setup starts no paid work.
3. `hoi4-imagegen comfy test` runs one small job. The text output says at once that the test has started. A first start can take a minute or two. Its answer shows the seconds the job waited and ran and a cost range from RunPod's catalogue price.
4. `hoi4-imagegen comfy progress` shows what runs now: the task, its stage and the elapsed time. It reads one small file, makes no network call, costs nothing, and always exits 0. On RunPod it shows the stage and the elapsed time only, because the worker sends no step counts, so `done`, `total` and `percent` are `null`.
5. `hoi4-imagegen comfy cancel` cancels what `progress` shows. It cancels only a job that is in this tool's own job log.
6. `hoi4-imagegen comfy stop` cancels every RunPod job this tool started that has not ended, and shows the workers still up.
7. `hoi4-imagegen comfy remove` deletes what this tool made on RunPod. See "Taking it all away".

### Change the look with a variant

A variant is a saved, named difference from the shipped portrait workflow. The shipped workflow is pinned and is never edited. A variant is a small file in your project, `.hoi4-imagegen/variants/<name>.json`, so it travels with the mod in Git. It lists the inputs it changes and nothing else, so it is a recorded difference from the defaults, and its history lists every edit.

* `hoi4-imagegen comfy variant controls` lists the controls (`style_prompt`, `negative_prompt`, `style_strength`, `guidance`, `steps`, `cfg`, `denoise`, `seed`, `candidates`, `background`, `background_image`). Each one is the workflow's own input behind a short name.
* `hoi4-imagegen comfy variant set grim steps=8 style_strength=0.8` makes the variant or edits it. A photo variant is the default, and `--mode text_to_image` makes a text one. `raw:<node>:<class>:<input>=<value>` edits any input of the workflow.
* `comfy variant list`, `comfy variant show grim` and `comfy variant unset grim steps` read and edit it. `show --workflow <the pinned api file>` puts each default beside the change.
* `comfy variant reset grim` takes every change out, so the variant is the defaults again. `comfy variant remove grim` deletes the file.
* A list item can name `"variant": "grim"`, and `comfy batch run --variant grim` is the variant of the items that name none. A default variant of the other mode is skipped, and the item's result says `variant_skipped`. An item's own seed and prompt always win over the variant.
* Each portrait's result records `variant` (its name and every change, or `null` for the defaults) and the `seed` it was made with. The contact sheet shows both. If a pin change removes something a variant changes, the item fails with `variant_stale` and the run goes on.

### Show more than one style candidate

The photo workflow renders three style candidates of every source portrait. Earlier versions of this tool downloaded only the first, so the other two were paid for and never seen. On RunPod the tool therefore renders **one** candidate by default, and leaves the other two out of the workflow it sends. Each extra candidate costs about a third of the item's render time, which is Pod time you pay for.

* `comfy batch run list.json --candidates 2` (or `3`) renders and fetches more. The count comes from the item's `"candidates": 2`, else its variant (`comfy variant set grim candidates=2`), else the `--candidates` flag of the run, else 1. `comfy batch check` takes the flag too, and refuses a count that is not 1, 2 or 3 or that sits on a text item.
* The count only applies to a photo (source) item. The shipped workflow file is never changed: each item gets its own copy, and the nodes of the candidates it does not render are removed from that copy. If a pin change took away a node the tool needs for this, the item fails with `variant_stale` and the run goes on.
* With 2 or 3 candidates, every one is fetched to `.hoi4-imagegen/batch/<name>_candidate<N>.png`. Candidate 1 is also the item's `master_png`, game PNG and DDS, exactly as with one candidate. The item's result lists them in `files.candidates` (`index`, `seed` and `master_png`) and says `candidates: N`. The contact sheet grows by one column per extra candidate, each captioned `final, seed <seed>`, so you can compare them and pick by seed.


### By hand, with the ready RunPod template

To make portraits in ComfyUI yourself, without this tool, deploy the public template [HOI4 Portraits ComfyUI](https://console.runpod.io/deploy?template=b9ubvqo5do&ref=9t44ghaf) (the link is a referral link). It starts RunPod's own ComfyUI image with the HOI4 portrait workflows installed on launch. It uses no volume, so nothing is kept and nothing bills after you remove the Pod.

1. Pick a GPU with 16 GB or more and set `COMFYUI_PASSWORD` to 12 characters or more.
2. Deploy, then open port 8188 from **Connect** and sign in with that password. The models download in the background. Wait one to six minutes after start before you generate.
3. Open **Workflows**, then **hoi4_portraits**, and generate.
4. Download your results, then terminate the Pod.

The [portrait workflow's guide](https://github.com/klimPaskov/comfyui-hoi4-portraits#runpod) has the details.

### Your RunPod account may be shared

Other programs may own endpoints and pods on the same RunPod account. This tool acts only on ids it made itself.

* Before it creates anything, `comfy setup` lists your endpoints, templates and pods and saves their ids (ids only, no names or settings) in `baseline.json` in the route folder.
* Every id this tool creates is written to the route file at the moment of creation, before anything else happens.
* `stop`, `cancel`, `remove` and every recovery act only on those recorded ids. Never on a name, a name prefix or "all". An endpoint or a pod of another program stays untouched even when its name looks like ours.
* An id in the route file that is also in the baseline is treated as not ours and is left alone (`ownership_conflict`).
* Spend is counted from this tool's own job log, never from your account balance.

### Taking it all away

`hoi4-imagegen comfy remove` stops this tool's open jobs and then deletes the endpoints it made. It asks no question. It reads the list back and shows `billable_left`, the ids of ours that are still on the account.

If RunPod still lists something of ours after the delete, `comfy status` shows `remote.removal` as `pending`. A marker in the route file makes the next `comfy` command finish the removal.

### On your own computer

A local ComfyUI is optional and only for people who already run one.

1. Start ComfyUI. Its usual address is `http://127.0.0.1:8188`.
2. `hoi4-imagegen comfy use local` (add `--endpoint <url>` for another address). Until you run this, `comfy status` does not look at your computer at all.
3. `hoi4-imagegen comfy status` lists the model files ComfyUI offers and the ones the template needs but lacks.
4. `hoi4-imagegen comfy test` makes one small picture and keeps it as `last-test.png` in the route folder.

This tool installs no models and no nodes on your computer. Install them in ComfyUI itself. `comfy stop` stops nothing on this route. ComfyUI runs on your computer and this tool never starts or stops it. `comfy cancel` cancels the picture that is being made. The sdxl template ran on a graphics card with 12 GB of memory. On Windows with an AMD card, use ComfyUI's official AMD portable build. The sdxl template ran on an AMD card with 12 GB of memory with it.

### Templates

One template runs on both routes. Choose it with `--template` on `comfy use`:

| Template | Model | worker-comfyui image | Smallest RunPod GPU chosen |
|---|---|---|---|
| `sdxl` (the default) | Stable Diffusion XL base 1.0 | `5.11.0-sdxl` | 16 GB |
| `sd3` | Stable Diffusion 3 medium | `5.11.0-sd3` | 24 GB |
| `flux1-schnell` | FLUX.1 schnell, 4 steps | `5.11.0-flux1-schnell` | 24 GB |
| `flux1-dev` | FLUX.1 dev, 20 steps (non-commercial weights) | `5.11.0-flux1-dev` | 24 GB |

A project can use its own workflow file with `workflow` under `[providers.comfyui]` in `.hoi4-imagegen/config.toml`, or a bundled one with `workflow = "builtin:flux1-schnell"`. A project that sets its own `endpoint` there keeps using that server and ignores the route.

### What RunPod costs

RunPod bills each second a worker runs, at its published price for the endpoint's GPU pool. Setup reads that price per GPU hour from RunPod's catalogue and chooses the cheapest pools with enough memory. A worker's first start (a cold start) is billed too. The estimate is an upper bound: the longest wait plus the longest run on one worker at the dearest chosen pool. The bill on RunPod is the real cost.

### When something fails

Every failure has a code and a next step:

| Code | What to do |
|---|---|
| `no_route` | Run `comfy use local` or `comfy use remote` |
| `missing_key` | Paste the RunPod key in Setup, or set `RUNPOD_API_KEY` |
| `key_scope_missing` | Make a key with the permission the message names |
| `no_endpoint` | Run `comfy setup` (`comfy test` does it for you) |
| `local_unreachable` | Start ComfyUI, or set its address with `comfy use local --endpoint <url>` |
| `missing_models` | Install the listed model files, or choose another template |
| `auth_failed` | Check the key |
| `rate_limited` | Wait the time RunPod named |
| `queue_timeout` | No worker took the job within 10 minutes. It was cancelled. Try later, or run `comfy setup` again |
| `job_failed` | The workflow failed on the worker. The message says why |
| `runpod_unavailable` | RunPod had a server error. Try again later |
| `removal_pending` | RunPod still lists something this tool made. The next `comfy` command finishes the removal |
| `bad_setting` | The only setting is `setup-keychain` with the values `on` or `off` |

After a run, a cancel or an error, no job of this tool stays queued: the tool cancels the job itself. Every job it starts and ends is recorded in `runpod-jobs.jsonl` beside the route file, which is how `comfy stop` finds them.

### Where the files are

The route file is `hoi4-imagegen/comfy/route.json` in your user data folder (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS, `~/.local/share` on Linux). `HOI4_IMAGEGEN_COMFY_DIR` names another folder. It holds no key. The same folder holds `baseline.json`, `progress.json`, `runpod-jobs.jsonl` and `settings.json`.

### Setting: read the keys HOI4 Agentic Setup saved (macOS)

`hoi4-imagegen config set setup-keychain on` (or `off`) and `hoi4-imagegen config get setup-keychain` show or change whether this tool reads the keys that HOI4 Agentic Setup saved in the operating system's credential store. The default is off on macOS, because the Keychain asks for your password, and on everywhere else. The variable `HOI4_IMAGEGEN_SETUP_KEYCHAIN` (1 or 0) wins over the saved setting. This is not verified on a Mac.
