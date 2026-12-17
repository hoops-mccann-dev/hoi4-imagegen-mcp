//! Interface reskin: the pieces of the game's window skin that a mod restyles as one set.
//!
//! A reskin replaces vanilla's interface textures in place. Each piece is written at vanilla's own texture path, at
//! vanilla's exact size and frame count, so every vanilla sprite that draws the texture (`GFX_tiled_window`,
//! `GFX_mini_tooltip`, the `ToolTip` text box) shows the mod's art without a `.gfx` edit. The asset name of an
//! `interface_skin` asset is the piece id, which is the vanilla file's stem, and it alone fixes the canvas, frames,
//! folder and file name ([`piece_profile`]).
//!
//! Measured on HOI4 1.20.1.0: the sprite blocks in `interface/core.gfx`, `interface/general_stuff.gfx`,
//! `interface/countrytechtreeview.gfx`, `interface/countrydiplomacyview.gfx`, `interface/menubar.gfx` and the
//! `ToolTip` text box in `interface/core.gui`, and the DDS headers of every texture (A8R8G8B8, no mipmaps). The
//! pieces are the most used skin textures: the window frames that `.gui` files name most often, the tooltips, the
//! standard text buttons, the close button, the tabs and the standard list box scrollbar.
//!
//! Window frames are 9-slice tiles (`corneredTileSpriteType` with `borderSize`): the game draws the corners as they
//! are, repeats the edges along the window and tiles the middle. [`nine_slice_findings`] refuses a piece whose frame
//! band reaches past vanilla's border or whose middle and edges do not repeat without a seam. [`palette_of`] and
//! [`palette_distance`] keep the set on one palette.

use serde::Serialize;
use serde_json::json;

use crate::error::{Error, Result};
use crate::family::Family;
use crate::pixels::Rgba;
use crate::profile::Profile;
use crate::validate::{Finding, Level};

/// What a piece is in the window skin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PieceRole {
    /// A window frame or window background tile.
    Window,
    /// A tooltip background tile.
    Tooltip,
    /// A text button or the close button.
    Button,
    /// A tab button.
    Tab,
    /// A part of the standard list box scrollbar.
    Scrollbar,
}

/// One piece of the window skin, as vanilla defines it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkinPiece {
    /// Piece id: the vanilla file's stem, and the asset name of the piece.
    pub id: &'static str,
    /// Vanilla texture path, which the piece replaces.
    pub texture: &'static str,
    /// Size of one frame, as the vanilla DDS measures (some differ from the sprite's declared `size`).
    pub frame: [u32; 2],
    /// Frames in the horizontal strip (`noOfFrames`).
    pub frames: u32,
    /// The 9-slice `borderSize` the game draws the texture with, the smallest of every vanilla user. `None` for a
    /// texture drawn as it is.
    pub border: Option<[u32; 2]>,
    /// Brightness of each frame relative to frame 1, measured on vanilla's strip: the tool draws frame 1 and derives
    /// the others. Empty for a single frame.
    pub states: &'static [f64],
    /// What each frame shows.
    pub state_names: &'static [&'static str],
    /// The vanilla sprites that draw this texture, and so show the mod's piece.
    pub sprites: &'static [&'static str],
    /// The role in the skin.
    pub role: PieceRole,
    /// The `.gfx` (or `.gui`) file the sprite and border were read from.
    pub measured_in: &'static str,
    /// The piece's form, as a prompt rule. `{w}` and `{h}` are the frame, `{bx}` and `{by}` the border.
    pub form: &'static str,
}

impl SkinPiece {
    /// Size of the whole strip.
    pub fn strip(&self) -> [u32; 2] {
        [self.frame[0] * self.frames.max(1), self.frame[1]]
    }

    /// The folder of the vanilla texture.
    pub fn folder(&self) -> &'static str {
        self.texture.rsplit_once('/').map_or("", |(d, _)| d)
    }

    /// The form rule with the numbers filled in.
    pub fn form_rule(&self) -> String {
        let [bx, by] = self.border.unwrap_or([0, 0]);
        self.form
            .replace("{bx}", &bx.to_string())
            .replace("{by}", &by.to_string())
            .replace("{iw}", &self.frame[0].saturating_sub(2 * bx).to_string())
            .replace("{ih}", &self.frame[1].saturating_sub(2 * by).to_string())
    }
}

const WINDOW_FORM: &str = "A Hearts of Iron IV window frame tile seen straight on, filling the {w}x{h} canvas edge to edge: the frame band, its bevel, rivets and corner ornaments lie within {bx} px of the left and right edges and {by} px of the top and bottom edges. The game repeats the edges and tiles the middle, so the middle {iw}x{ih} area is one plain, even surface with no motif, no vignette and no light falloff, and each edge band looks the same along its whole length.";
const PLAIN_FORM: &str = "A Hearts of Iron IV window background tile seen straight on, filling the {w}x{h} canvas edge to edge: a thin bevelled rim within {bx} px of each edge around a plain, even surface. The game repeats the edges and tiles the middle {iw}x{ih} area, so it has no motif, no vignette and no light falloff.";
const TOOLTIP_FORM: &str = "A Hearts of Iron IV tooltip background tile seen straight on, filling the {w}x{h} canvas edge to edge: a thin outline and rim within {bx} px of each edge around a plain dark surface that text sits on. The game repeats the edges and tiles the middle {iw}x{ih} area, so it is even, with no motif and no light falloff.";
const BUTTON_FORM: &str = "A Hearts of Iron IV text button plate seen straight on, filling the {w}x{h} canvas edge to edge: one horizontal plate with slightly rounded corners, a thin dark outline, a soft bevel and a lighter top edge. The face is plain: the game draws the label on it and darkens or lights the whole plate for hover and press.";
const CLOSE_FORM: &str = "A Hearts of Iron IV close button seen straight on, filling the {w}x{h} canvas: a small square plate with a bevelled rim and a bold X across its face.";
const ICON_BUTTON_FORM: &str = "A Hearts of Iron IV small icon button plate seen straight on, filling the {w}x{h} canvas: a rounded plate with a bevelled rim and a plain face, since the game draws an icon on it. Draw the normal state only: the tool makes the selected state.";
const TAB_FORM: &str = "A Hearts of Iron IV tab button seen straight on, filling the {w}x{h} canvas edge to edge: a wide flat plate with a thin bevelled frame and a plain face, since the game writes the tab's name on it. Draw the active tab only: the tool makes the inactive state.";
const ARROW_FORM: &str = "A Hearts of Iron IV scrollbar arrow button seen straight on, filling the {w}x{h} canvas: a small plain triangle arrow on transparency, pointing {dir}, with a thin dark outline.";
const DRAGER_FORM: &str =
    "A Hearts of Iron IV scrollbar handle seen straight on, filling the {w}x{h} canvas: a small round, bevelled knob on transparency.";
const TRACK_FORM: &str = "A Hearts of Iron IV scrollbar track tile seen straight on, filling the {w}x{h} canvas edge to edge: a thin dark groove with a one or two pixel rim within {bx} px of each edge and a plain middle that the game repeats.";
const BAR_FORM: &str = "A Hearts of Iron IV scrollbar background seen straight on, filling the {w}x{h} canvas edge to edge: a narrow dark channel whose end caps lie within {by} px of the top and bottom ({bx} px of the left and right for a horizontal one), with a plain middle that the game repeats along its length.";

const WINDOW_LIST: &str = "interface/core.gfx, interface/countrytechtreeview.gfx";

macro_rules! piece {
    ($id:literal, $dir:literal, [$w:literal, $h:literal], $frames:literal, $border:expr, $states:expr, $names:expr, $sprites:expr, $role:ident, $file:expr, $form:expr) => {
        SkinPiece {
            id: $id,
            texture: concat!($dir, "/", $id, ".dds"),
            frame: [$w, $h],
            frames: $frames,
            border: $border,
            states: $states,
            state_names: $names,
            sprites: $sprites,
            role: PieceRole::$role,
            measured_in: $file,
            form: $form,
        }
    };
}

const ONE: &[&str] = &["normal"];

/// Every piece of the reskin set, measured on HOI4 1.20.1.0.
pub const PIECES: &[SkinPiece] = &[
    piece!("tiled_window", "gfx/interface/tiles", [192, 192], 1, Some([64, 64]), &[], ONE, &["GFX_tiled_window"], Window, WINDOW_LIST, WINDOW_FORM),
    piece!(
        "tiled_window2_1b_border",
        "gfx/interface/tiles",
        [190, 190],
        1,
        Some([64, 64]),
        &[],
        ONE,
        &["GFX_tiled_window2_1b_border"],
        Window,
        WINDOW_LIST,
        WINDOW_FORM
    ),
    piece!(
        "tiled_window_1b_border",
        "gfx/interface/tiles",
        [190, 190],
        1,
        Some([64, 64]),
        &[],
        ONE,
        &["GFX_tiled_window_1b_border"],
        Window,
        WINDOW_LIST,
        WINDOW_FORM
    ),
    piece!(
        "tiled_window_1b_thin_border",
        "gfx/interface/tiles",
        [190, 190],
        1,
        Some([64, 64]),
        &[],
        ONE,
        &["GFX_tiled_window_1b_thin_border"],
        Window,
        WINDOW_LIST,
        WINDOW_FORM
    ),
    piece!(
        "tiled_plain_bg",
        "gfx/interface/tiles",
        [190, 190],
        1,
        Some([64, 64]),
        &[],
        ONE,
        &["GFX_tiled_plain_bg"],
        Window,
        WINDOW_LIST,
        PLAIN_FORM
    ),
    piece!("tiled_bg", "gfx/interface/tiles", [192, 192], 1, Some([64, 64]), &[], ONE, &["GFX_tiled_bg"], Window, WINDOW_LIST, PLAIN_FORM),
    piece!(
        "tiled_window_small",
        "gfx/interface/tiles",
        [95, 95],
        1,
        Some([32, 32]),
        &[],
        ONE,
        &["GFX_tiled_window_small", "GFX_intel_ledger_tabbed_panel_bg"],
        Window,
        "interface/core.gfx, interface/countryintelledger.gfx",
        WINDOW_FORM
    ),
    // the ToolTip text box draws this texture with borderSize 18 (interface/core.gui); the cornered sprites use 32
    piece!(
        "tiles_dialog",
        "gfx/interface/tiles",
        [96, 96],
        1,
        Some([18, 18]),
        &[],
        ONE,
        &["ToolTip", "GFX_focus_tooltip", "SandboxFloaterBackground", "HotjoinRequestBackground", "nudge_bg"],
        Tooltip,
        "interface/core.gui (ToolTip), interface/core.gfx, interface/nationalfocusview.gfx",
        TOOLTIP_FORM
    ),
    piece!(
        "tiled_mini_dialog",
        "gfx/interface/tiles",
        [26, 26],
        1,
        Some([12, 12]),
        &[],
        ONE,
        &["GFX_mini_tooltip", "GFX_mini_bg"],
        Tooltip,
        "interface/core.gfx",
        TOOLTIP_FORM
    ),
    piece!("button_123x34", "gfx/interface", [123, 36], 1, None, &[], ONE, &["GFX_button_123x34"], Button, "interface/core.gfx", BUTTON_FORM),
    piece!("button_148x34", "gfx/interface", [148, 36], 1, None, &[], ONE, &["GFX_button_148x34"], Button, "interface/core.gfx", BUTTON_FORM),
    piece!(
        "button_221x34",
        "gfx/interface",
        [221, 36],
        1,
        None,
        &[],
        ONE,
        &["GFX_button_221x34", "GFX_button_221x34_anim", "GFX_factions_button_collect_extra_long"],
        Button,
        "interface/core.gfx",
        BUTTON_FORM
    ),
    piece!(
        "closebutton",
        "gfx/interface",
        [32, 33],
        1,
        None,
        &[],
        ONE,
        &["GFX_closebutton", "option_closebutton"],
        Button,
        "interface/general_stuff.gfx",
        CLOSE_FORM
    ),
    // frame 2 (selected) is 1.40 times as bright as frame 1 in vanilla's strip
    piece!(
        "icon_button_45x32",
        "gfx/interface/buttons",
        [45, 32],
        2,
        None,
        &[1.0, 1.40],
        &["normal", "selected"],
        &["GFX_icon_button_45x32"],
        Button,
        "interface/core.gfx",
        ICON_BUTTON_FORM
    ),
    // frame 2 (inactive) is 0.54 times as bright as frame 1 (active) in vanilla's strips
    piece!(
        "tab_large",
        "gfx/interface",
        [258, 42],
        2,
        None,
        &[1.0, 0.54],
        &["active", "inactive"],
        &["GFX_tab_large"],
        Tab,
        "interface/countrydiplomacyview.gfx",
        TAB_FORM
    ),
    piece!(
        "tab_small_110",
        "gfx/interface",
        [105, 37],
        2,
        None,
        &[1.0, 0.535],
        &["active", "inactive"],
        &["GFX_settings_ingame_tab"],
        Tab,
        "interface/menubar.gfx",
        TAB_FORM
    ),
    piece!("scroll_up", "gfx/interface", [16, 16], 1, None, &[], ONE, &["GFX_scroll_up"], Scrollbar, "interface/general_stuff.gfx", ARROW_FORM),
    piece!("scroll_down", "gfx/interface", [16, 16], 1, None, &[], ONE, &["GFX_scroll_down"], Scrollbar, "interface/general_stuff.gfx", ARROW_FORM),
    piece!("scroll_left", "gfx/interface", [16, 16], 1, None, &[], ONE, &["GFX_scroll_left"], Scrollbar, "interface/general_stuff.gfx", ARROW_FORM),
    piece!("scroll_right", "gfx/interface", [16, 16], 1, None, &[], ONE, &["GFX_scroll_right"], Scrollbar, "interface/general_stuff.gfx", ARROW_FORM),
    piece!(
        "scroll_drager",
        "gfx/interface",
        [16, 16],
        1,
        None,
        &[],
        ONE,
        &["GFX_scroll_drager"],
        Scrollbar,
        "interface/general_stuff.gfx",
        DRAGER_FORM
    ),
    piece!(
        "scroll_track",
        "gfx/interface",
        [12, 12],
        1,
        Some([4, 4]),
        &[],
        ONE,
        &["GFX_scroll_track"],
        Scrollbar,
        "interface/general_stuff.gfx",
        TRACK_FORM
    ),
    piece!(
        "scroll_track_horisontal",
        "gfx/interface",
        [12, 12],
        1,
        Some([4, 4]),
        &[],
        ONE,
        &["GFX_scroll_track_horisontal"],
        Scrollbar,
        "interface/general_stuff.gfx",
        TRACK_FORM
    ),
    piece!(
        "scrollbar_vertical_bg",
        "gfx/interface",
        [18, 156],
        1,
        Some([0, 52]),
        &[],
        ONE,
        &["GFX_scrollbar_vertical_bg"],
        Scrollbar,
        "interface/general_stuff.gfx",
        BAR_FORM
    ),
    piece!(
        "scrollbar_horisontal_bg",
        "gfx/interface",
        [156, 18],
        1,
        Some([52, 0]),
        &[],
        ONE,
        &["GFX_scrollbar_horisontal_bg"],
        Scrollbar,
        "interface/general_stuff.gfx",
        BAR_FORM
    ),
];

/// Skin textures the set does not make, with the reason. A modder replaces them by hand or with `gui_texture`.
pub const NOT_COVERED: &[(&str, &str)] = &[
    (
        "gfx/interface/topbar/background.dds",
        "the top bar is one 2346x87 picture (27:1) whose cut-outs and slots the topbar .gui positions about forty elements on; an image model cannot draw that layout at that aspect, so a reskin repaints vanilla's file by hand or recolours it",
    ),
    (
        "gfx/interface/tiles/tiled_window_transparent.dds",
        "a nearly empty 95x95 tile drawn with borderSize 1 (334 uses): it lets windows show through, so it has no look to restyle",
    ),
    (
        "button_*, tab_* and *_tab textures of single windows",
        "vanilla has 856 interface texture sizes; the set covers the shared skin, and a window's own art is a gui_texture of that window's size",
    ),
];

/// The piece with this id.
pub fn piece(id: &str) -> Option<&'static SkinPiece> {
    PIECES.iter().find(|p| p.id == id)
}

/// Every piece id, in set order.
pub fn piece_ids() -> Vec<&'static str> {
    PIECES.iter().map(|p| p.id).collect()
}

/// The profile of one piece: the `interface_skin` profile with the piece's canvas, frames, folder and form. Any other
/// family's profile is returned unchanged, so callers can apply this to every profile they build for an asset.
pub fn piece_profile(base: Profile, asset: &str) -> Result<Profile> {
    if base.family != Family::InterfaceSkin {
        return Ok(base);
    }
    let p = piece(asset).ok_or_else(|| {
        Error::Invalid(format!(
            "'{asset}' is not an interface skin piece. The asset name of an interface_skin asset is the piece id, one of: {}",
            piece_ids().join(", ")
        ))
    })?;
    let mut out = base;
    out.canvas = p.frame;
    out.accepted = vec![p.frame];
    out.frames = p.frames.max(1);
    out.margin = 0;
    out.imagegen.folder = p.folder().to_string();
    out.imagegen.prefix = String::new();
    out.imagegen.sprite = None;
    out.source = format!(
        "Vanilla {} ({}x{} per frame, {} frame{}{}), measured on HOI4 1.20.1.0 in {}.",
        p.texture,
        p.frame[0],
        p.frame[1],
        p.frames,
        if p.frames == 1 { "" } else { "s" },
        p.border.map(|b| format!(", borderSize {}x{}", b[0], b[1])).unwrap_or_default(),
        p.measured_in
    );
    if let Some(v) = out.vanilla.as_mut() {
        v.canvas = p.frame;
        v.source = out.source.clone();
    }
    let dir = match p.id {
        "scroll_up" => "up",
        "scroll_down" => "down",
        "scroll_left" => "left",
        "scroll_right" => "right",
        _ => "",
    };
    out.imagegen.prompt.rules.insert(0, p.form_rule().replace("{dir}", dir));
    Ok(out)
}

/// Contrast (largest channel difference, premultiplied, in levels) above which a column or row is part of the frame
/// band rather than the even middle. Vanilla's middles vary by under 5 levels between neighbours, so 10 keeps their
/// grain out and finds every vanilla frame band inside its border.
const BAND_CONTRAST: f64 = 10.0;
/// Mean difference, in levels, between the two ends of a repeated part above which the repeat shows a seam. Vanilla's
/// pieces measure 1.7 at most.
const SEAM_LEVELS: f64 = 6.0;

/// Premultiplied colour and alpha of a pixel.
fn pm(px: [u8; 4]) -> [f64; 4] {
    let a = f64::from(px[3]) / 255.0;
    [f64::from(px[0]) * a, f64::from(px[1]) * a, f64::from(px[2]) * a, f64::from(px[3])]
}

fn diff(a: [f64; 4], b: [f64; 4]) -> f64 {
    (0..4).map(|i| (a[i] - b[i]).abs()).fold(0.0, f64::max)
}

fn mean_abs(a: [f64; 4], b: [f64; 4]) -> f64 {
    (0..4).map(|i| (a[i] - b[i]).abs()).sum::<f64>() / 4.0
}

/// What [`nine_slice`] measured on a 9-slice piece.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NineSlice {
    /// The border the game draws with.
    pub border: [u32; 2],
    /// How far the frame band reaches in from the left, right, top and bottom edges.
    pub band: [u32; 4],
    /// Mean difference between the two ends of the tiled middle, across and down.
    pub middle_seam: [f64; 2],
    /// Largest mean difference between the two ends of an edge band.
    pub edge_seam: f64,
    /// Grain of the middle: mean difference between neighbouring columns.
    pub grain: f64,
}

/// Measure how a 9-slice piece stretches: how deep its frame band is, and whether its middle and edges repeat
/// without a seam. An axis whose border is 0 is drawn whole along that axis and is not measured.
pub fn nine_slice(img: &Rgba, border: [u32; 2]) -> NineSlice {
    let (w, h) = (img.width, img.height);
    let [bx, by] = border;
    let (cx0, cx1) = if bx > 0 && w > 2 * bx { (bx, w - bx) } else { (0, w) };
    let (cy0, cy1) = if by > 0 && h > 2 * by { (by, h - by) } else { (0, h) };
    // the middle's colour is taken from the central half of the middle, so a frame band that reaches past the border
    // into the middle cannot become the colour the band is measured against
    let (qx, qy) = ((cx1 - cx0) / 4, (cy1 - cy0) / 4);
    let mut middle: Vec<[f64; 4]> = Vec::new();
    for y in cy0 + qy..cy1 - qy {
        for x in cx0 + qx..cx1 - qx {
            middle.push(pm(img.px(x, y)));
        }
    }
    let median = |i: usize| {
        let mut v: Vec<f64> = middle.iter().map(|p| p[i]).collect();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let centre = [median(0), median(1), median(2), median(3)];
    let mut grain = 0.0;
    let mut n = 0.0;
    for y in cy0..cy1 {
        for x in cx0 + 1..cx1 {
            grain += mean_abs(pm(img.px(x, y)), pm(img.px(x - 1, y)));
            n += 1.0;
        }
    }
    let grain = if n > 0.0 { grain / n } else { 0.0 };
    let threshold = BAND_CONTRAST.max(4.0 * grain);
    // the profile across the width (each column averaged over the central rows) and down the height
    let (ry0, ry1, rx0, rx1) = (cy0 + qy, cy1 - qy, cx0 + qx, cx1 - qx);
    let col = |x: u32| {
        let mut s = [0.0; 4];
        for y in ry0..ry1 {
            let p = pm(img.px(x, y));
            (0..4).for_each(|i| s[i] += p[i]);
        }
        s.map(|v| v / f64::from((ry1 - ry0).max(1)))
    };
    let row = |y: u32| {
        let mut s = [0.0; 4];
        for x in rx0..rx1 {
            let p = pm(img.px(x, y));
            (0..4).for_each(|i| s[i] += p[i]);
        }
        s.map(|v| v / f64::from((rx1 - rx0).max(1)))
    };
    let reach = |n: u32, at: &dyn Fn(u32) -> [f64; 4], from_end: bool| -> u32 {
        (0..n / 2).filter(|&i| diff(at(if from_end { n - 1 - i } else { i }), centre) > threshold).map(|i| i + 1).max().unwrap_or(0)
    };
    let band = [
        if bx > 0 { reach(w, &col, false) } else { 0 },
        if bx > 0 { reach(w, &col, true) } else { 0 },
        if by > 0 { reach(h, &row, false) } else { 0 },
        if by > 0 { reach(h, &row, true) } else { 0 },
    ];
    let pair_mean = |pairs: &mut dyn Iterator<Item = ((u32, u32), (u32, u32))>| {
        let (mut s, mut k) = (0.0, 0.0);
        for (a, b) in pairs {
            s += mean_abs(pm(img.px(a.0, a.1)), pm(img.px(b.0, b.1)));
            k += 1.0;
        }
        if k > 0.0 {
            s / k
        } else {
            0.0
        }
    };
    let across = if bx > 0 && cx1 - cx0 > 1 { pair_mean(&mut (cy0..cy1).map(|y| ((cx0, y), (cx1 - 1, y)))) } else { 0.0 };
    let down = if by > 0 && cy1 - cy0 > 1 { pair_mean(&mut (cx0..cx1).map(|x| ((x, cy0), (x, cy1 - 1)))) } else { 0.0 };
    let mut edge_seam: f64 = 0.0;
    if bx > 0 && by > 0 && cx1 - cx0 > 1 {
        edge_seam = edge_seam.max(pair_mean(&mut (0..by).map(|y| ((cx0, y), (cx1 - 1, y)))));
        edge_seam = edge_seam.max(pair_mean(&mut (h - by..h).map(|y| ((cx0, y), (cx1 - 1, y)))));
    }
    if bx > 0 && by > 0 && cy1 - cy0 > 1 {
        edge_seam = edge_seam.max(pair_mean(&mut (0..bx).map(|x| ((x, cy0), (x, cy1 - 1)))));
        edge_seam = edge_seam.max(pair_mean(&mut (w - bx..w).map(|x| ((x, cy0), (x, cy1 - 1)))));
    }
    NineSlice { border, band, middle_seam: [across, down], edge_seam, grain }
}

/// Code of a 9-slice piece whose frame band reaches past vanilla's border.
pub const BORDER_CODE: &str = "GFX-NINE-SLICE-BORDER";
/// Code of a 9-slice piece whose middle or edges show a seam when repeated.
pub const SEAM_CODE: &str = "GFX-NINE-SLICE-SEAM";

/// Errors for a 9-slice piece that would not stretch cleanly: a frame band deeper than the border (the game would
/// repeat part of the frame across the window) or a middle or edge that shows a seam where it repeats.
pub fn nine_slice_findings(img: &Rgba, border: [u32; 2]) -> Vec<Finding> {
    let m = nine_slice(img, border);
    let mut out = Vec::new();
    let [bx, by] = border;
    let limits = [bx, bx, by, by];
    let sides = ["left", "right", "top", "bottom"];
    let over: Vec<String> = (0..4).filter(|&i| limits[i] > 0 && m.band[i] > limits[i]).map(|i| format!("{} {} px", sides[i], m.band[i])).collect();
    if !over.is_empty() {
        out.push(Finding {
            code: BORDER_CODE.into(),
            level: Level::Error,
            message: format!(
                "the frame band reaches past vanilla's borderSize of {bx}x{by} ({}): the game repeats everything inside the border, so part of the frame would be tiled across the window. Make the frame thinner, or generate again",
                over.join(", ")
            ),
            frame: Some(1),
            evidence: json!(m),
        });
    }
    let seam_limit = SEAM_LEVELS.max(2.5 * m.grain);
    if m.middle_seam[0] > seam_limit || m.middle_seam[1] > seam_limit || m.edge_seam > seam_limit {
        out.push(Finding {
            code: SEAM_CODE.into(),
            level: Level::Error,
            message: format!(
                "the middle or an edge band does not repeat cleanly (ends differ by {:.1} across, {:.1} down, {:.1} on the edges; at most {seam_limit:.1}): the game tiles them, so the window would show seams. Ask for an even middle with no light falloff",
                m.middle_seam[0], m.middle_seam[1], m.edge_seam
            ),
            frame: Some(1),
            evidence: json!(m),
        });
    }
    out
}

/// The `nine_slice` check of an `interface_skin` image: the 9-slice findings of frame 1 when the piece has a border,
/// nothing for a piece drawn as it is. An unknown piece id is an error finding.
pub fn piece_findings(piece_id: &str, img: &Rgba) -> Vec<Finding> {
    let Some(p) = piece(piece_id) else {
        return vec![Finding {
            code: "GFX-SKIN-PIECE-UNKNOWN".into(),
            level: Level::Error,
            message: format!(
                "'{piece_id}' is not an interface skin piece, so nothing says how the game draws it. Pieces: {}",
                piece_ids().join(", ")
            ),
            frame: None,
            evidence: json!({}),
        }];
    };
    let Some(border) = p.border else { return Vec::new() };
    let first = if p.frames > 1 && img.width.is_multiple_of(p.frames) {
        img.split_frames(p.frames).ok().and_then(|f| f.into_iter().next()).unwrap_or_else(|| img.clone())
    } else {
        img.clone()
    };
    nine_slice_findings(&first, border)
}

/// The palette signature of a piece: the CIELAB colour of the mean of its visible pixels (alpha above 128).
pub fn palette_of(img: &Rgba) -> Option<[f64; 3]> {
    let mut s = [0.0f64; 3];
    let mut n = 0.0;
    for p in img.data.chunks_exact(4) {
        if p[3] > 128 {
            (0..3).for_each(|i| s[i] += f64::from(p[i]));
            n += 1.0;
        }
    }
    (n > 0.0).then(|| lab([s[0] / n, s[1] / n, s[2] / n]))
}

fn lab(rgb: [f64; 3]) -> [f64; 3] {
    let lin = rgb.map(|c| {
        let c = c / 255.0;
        if c > 0.04045 {
            ((c + 0.055) / 1.055).powf(2.4)
        } else {
            c / 12.92
        }
    });
    let x = (0.4124 * lin[0] + 0.3576 * lin[1] + 0.1805 * lin[2]) / 0.95047;
    let y = 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
    let z = (0.0193 * lin[0] + 0.1192 * lin[1] + 0.9505 * lin[2]) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Distance between two palette signatures. Lightness counts a third: a scrollbar knob is lighter than a window by
/// nature, while a change of hue or saturation is what breaks a set. The 25 vanilla skin pieces lie within 10.4 of
/// their median.
pub fn palette_distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (((a[0] - b[0]) / 3.0).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Distance above which a piece is flagged as far from the set's palette.
pub const PALETTE_LIMIT: f64 = 18.0;

/// The median of palette signatures, channel by channel: the set's palette when no anchor is given.
pub fn median_palette(sigs: &[[f64; 3]]) -> Option<[f64; 3]> {
    if sigs.is_empty() {
        return None;
    }
    let med = |i: usize| {
        let mut v: Vec<f64> = sigs.iter().map(|s| s[i]).collect();
        v.sort_by(f64::total_cmp);
        let n = v.len();
        if n % 2 == 1 {
            v[n / 2]
        } else {
            (v[n / 2 - 1] + v[n / 2]) / 2.0
        }
    };
    Some([med(0), med(1), med(2)])
}

/// The state strip of a multi-frame piece: frame 1 as drawn, then each further frame at the brightness `levels`
/// gives it relative to frame 1 (alpha kept).
pub fn state_strip(img: &Rgba, levels: &[f64]) -> Result<Rgba> {
    if levels.len() < 2 || levels.iter().any(|l| !(0.05..=4.0).contains(l)) {
        return Err(Error::Invalid(format!("a state strip needs two or more brightness levels between 0.05 and 4, got {levels:?}")));
    }
    let frames: Vec<Rgba> = levels
        .iter()
        .map(|l| {
            let mut f = img.clone();
            for p in f.data.chunks_exact_mut(4) {
                for c in p.iter_mut().take(3) {
                    *c = (f64::from(*c) * l).round().clamp(0.0, 255.0) as u8;
                }
            }
            f
        })
        .collect();
    Rgba::join_frames(&frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ProfileSet;

    /// A synthetic window tile: a 10 px light frame band around an even dark middle.
    pub(crate) fn framed(w: u32, h: u32, band: u32, middle: [u8; 4], frame: [u8; 4]) -> Rgba {
        let mut img = Rgba::filled(w, h, middle);
        for y in 0..h {
            for x in 0..w {
                if x < band || y < band || x >= w - band || y >= h - band {
                    img.set_px(x, y, frame);
                }
            }
        }
        img
    }

    #[test]
    fn every_piece_is_a_whole_vanilla_texture() {
        let mut seen = std::collections::BTreeSet::new();
        for p in PIECES {
            assert!(seen.insert(p.id), "{} twice", p.id);
            crate::naming::validate_snake("asset", p.id).unwrap();
            assert!(p.texture.ends_with(&format!("/{}.dds", p.id)), "{}", p.texture);
            assert!(p.frames >= 1 && !p.sprites.is_empty());
            assert_eq!(p.state_names.len(), p.frames as usize, "{}", p.id);
            assert!(p.states.is_empty() == (p.frames == 1), "{}: a multi-frame piece derives its states", p.id);
            if let Some([bx, by]) = p.border {
                assert!(2 * bx < p.frame[0] || bx == 0, "{}", p.id);
                assert!(2 * by < p.frame[1] || by == 0, "{}", p.id);
            }
            assert!(!p.form_rule().contains("{bx}"), "{}", p.id);
        }
        assert_eq!(PIECES.len(), 25);
    }

    #[test]
    fn a_piece_profile_installs_at_vanillas_path_and_frames() {
        let base = ProfileSet::builtin().for_family(Family::InterfaceSkin).unwrap().clone();
        let p = piece_profile(base.clone(), "tab_large").unwrap();
        assert_eq!((p.canvas, p.frames), ([258, 42], 2));
        let files = crate::export::final_files(&p, p.canvas, "house_skin", "tab_large").unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].rel, "gfx/interface/tab_large.dds");
        assert_eq!(files[0].canvas, [516, 42]);
        assert!(p.imagegen.prompt.rules[0].starts_with("A Hearts of Iron IV tab button") && p.imagegen.prompt.rules[0].contains("{w}x{h}"));
        assert!(piece_profile(base, "tiled_windo").unwrap_err().to_string().contains("tiled_window"));
        let focus = ProfileSet::builtin().for_family(Family::Focus).unwrap().clone();
        assert_eq!(piece_profile(focus.clone(), "anything").unwrap(), focus, "other families pass through");
    }

    #[test]
    fn a_frame_inside_the_border_passes_and_a_deep_one_is_refused() {
        let good = framed(192, 192, 12, [20, 20, 20, 255], [120, 110, 90, 255]);
        assert!(nine_slice_findings(&good, [64, 64]).is_empty(), "{:?}", nine_slice(&good, [64, 64]));
        let deep = framed(192, 192, 80, [20, 20, 20, 255], [120, 110, 90, 255]);
        let f = nine_slice_findings(&deep, [64, 64]);
        assert!(f.iter().any(|x| x.code == BORDER_CODE && x.level == Level::Error), "{f:?}");
    }

    #[test]
    fn a_middle_with_light_falloff_shows_a_seam() {
        let mut img = framed(192, 192, 12, [20, 20, 20, 255], [120, 110, 90, 255]);
        for y in 12..180 {
            for x in 12..180 {
                let v = (20.0 + 0.4 * f64::from(x)) as u8;
                img.set_px(x, y, [v, v, v, 255]);
            }
        }
        let f = nine_slice_findings(&img, [64, 64]);
        assert!(f.iter().any(|x| x.code == SEAM_CODE), "{f:?}");
    }

    #[test]
    fn a_zero_border_axis_is_drawn_whole() {
        // a vertical scrollbar: end caps top and bottom, no border across
        let mut img = Rgba::filled(18, 156, [20, 20, 20, 255]);
        for y in (0..20).chain(136..156) {
            for x in 0..18 {
                img.set_px(x, y, [90, 90, 90, 255]);
            }
        }
        for y in 0..156 {
            img.set_px(0, y, [200, 200, 200, 255]);
        }
        assert!(nine_slice_findings(&img, [0, 52]).is_empty(), "{:?}", nine_slice(&img, [0, 52]));
    }

    #[test]
    fn palette_distance_weighs_hue_over_lightness() {
        let dark = palette_of(&Rgba::filled(4, 4, [30, 30, 28, 255])).unwrap();
        let light = palette_of(&Rgba::filled(4, 4, [110, 110, 104, 255])).unwrap();
        let red = palette_of(&Rgba::filled(4, 4, [150, 30, 30, 255])).unwrap();
        assert!(palette_distance(dark, light) < PALETTE_LIMIT, "{}", palette_distance(dark, light));
        assert!(palette_distance(dark, red) > PALETTE_LIMIT, "{}", palette_distance(dark, red));
        assert!(palette_of(&Rgba::new(4, 4)).is_none());
    }

    #[test]
    fn state_strip_scales_brightness_and_keeps_alpha() {
        let img = Rgba::filled(3, 2, [100, 50, 20, 200]);
        let s = state_strip(&img, &[1.0, 0.5]).unwrap();
        assert_eq!((s.width, s.height), (6, 2));
        assert_eq!(s.px(0, 0), [100, 50, 20, 200]);
        assert_eq!(s.px(4, 1), [50, 25, 10, 200]);
        assert!(state_strip(&img, &[1.0]).is_err());
    }
}
