//! How Hearts of Iron IV 1.19.5.0 finds each family's art, the companions it looks up next to it, and what the
//! mod's script must say so the lookup succeeds.
//!
//! The families fall into five kinds of lookup (evidence is file and line in the installed game):
//!
//! * **Full name.** Script names the sprite in full, for example a focus `icon = GFX_focus_x`. Every name works as
//!   long as the script writes it exactly, so the handoff gives the exact text.
//! * **Short key.** Script gives a key and the engine adds the prefix: idea `picture = x` is `GFX_idea_x`,
//!   decision `icon = x` is `GFX_decision_x`, a category's `icon = x` is `GFX_decision_category_x` and its
//!   `picture = x` is `GFX_decision_cat_picture_x`. The prefixes are strings in `hoi4.exe`.
//! * **Engine key.** The engine builds the name from a database key, so the asset name must equal that key: the
//!   sub-unit (`GFX_unit_<key>_icon_medium`, `_icon_medium_white` and the text icon `GFX_unit_<key>_icon_small`),
//!   the leader trait (`GFX_trait_<key>`), the technology (`GFX_<key>_medium`), an idea without a `picture`
//!   (`GFX_idea_<key>`, which is how officer corps spirits are drawn) and a raid type (`GFX_raid_type_icon_<key>`).
//! * **Numbered.** Division template symbols are `GFX_div_templ_<n>_large` and `GFX_div_templ_<n>_small`; the
//!   player picks one by number in the division designer.
//! * **File name.** No sprite at all: achievements (`gfx/achievements/<key>.dds`) and flags (`gfx/flags/<TAG>.tga`).
//!
//! Sprite names are compared without case in places (vanilla characters reference 20 portrait sprites in a case
//! that differs from the definition), but nothing in vanilla proves the lookup is case-insensitive, so every
//! name here keeps vanilla's exact case: `GFX_MODIFIER_<KEY>` is upper case like the 159 vanilla ones.

use crate::family::Family;
use crate::recipes::derived::DeriveKind;

/// How the game finds a family's sprite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKind {
    /// Script names the sprite in full: any name works when the script uses it exactly.
    FullName,
    /// Script gives a short key and the engine adds the prefix.
    ShortKey,
    /// The engine builds the name from a database key, which must be the asset name.
    EngineKey,
    /// The engine builds the name from a number the player picks.
    Numbered,
    /// The engine loads a file by name; there is no sprite.
    FileName,
}

impl LookupKind {
    /// Stable id.
    pub fn as_str(self) -> &'static str {
        match self {
            LookupKind::FullName => "full_name",
            LookupKind::ShortKey => "short_key",
            LookupKind::EngineKey => "engine_key",
            LookupKind::Numbered => "numbered",
            LookupKind::FileName => "file_name",
        }
    }
}

/// The vanilla lookup of one family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lookup {
    /// Kind of lookup.
    pub kind: LookupKind,
    /// What the mod writes so the game finds the art. `{sprite}` is the main sprite name, `{asset}` the asset name.
    pub script: &'static str,
    /// Where vanilla shows the lookup (installed game, 1.19.5.0).
    pub evidence: &'static str,
    /// An asset name for which the tool's sprite names must equal vanilla sprites, for the test against the game.
    /// `None` for families whose vanilla names are free-form.
    pub vanilla_example: Option<&'static str>,
}

/// The vanilla lookup of a family.
pub fn lookup_of(family: Family) -> Lookup {
    use Family::*;
    use LookupKind::*;
    let l = |kind, script, evidence, vanilla_example| Lookup { kind, script, evidence, vanilla_example };
    match family {
        Focus => l(FullName, "national focus: icon = {sprite}", "common/national_focus/*.txt: all 3,007 icon values are full GFX_ names (interface/goals.gfx:755 GFX_focus_generic_industry_1)", None),
        IdeaSpirit | IdeaConcern => l(ShortKey, "idea: picture = {asset}", "common/ideas/CSA.txt:8 picture = generic_air_manufacturer_2 -> interface/ideas.gfx:1069 GFX_idea_generic_air_manufacturer_2; 1,400 of 1,455 short picture keys resolve to GFX_idea_<key>; hoi4.exe has the string GFX_idea_", Some("generic_air_manufacturer_2")),
        OfficerCorpsSpirit => l(EngineKey, "name the officer corps spirit idea {asset} (an idea without picture is drawn with GFX_idea_<idea key>), or write picture = {asset}", "common/ideas/army_spirits.txt:4 bold_attack_spirit has no picture -> interface/officer_corp_spirits.gfx:15 GFX_idea_bold_attack_spirit", Some("bold_attack_spirit")),
        Decision => l(ShortKey, "decision: icon = {asset}", "common/decisions/ARG.txt:764 icon = oil -> interface/decisions.gfx:723 GFX_decision_oil; 91 of 104 short keys resolve; hoi4.exe has GFX_decision_", Some("oil")),
        DecisionCategoryIcon => l(ShortKey, "decision category: icon = {asset}", "common/decisions/categories/00_decision_categories.txt:16 icon = generic_propaganda -> interface/decisions.gfx:22 GFX_decision_category_generic_propaganda; hoi4.exe has GFX_decision_category_", Some("generic_propaganda")),
        DecisionCategoryPicture => l(ShortKey, "decision category: picture = {asset}", "common/decisions/categories/CHI_decision_categories.txt:166 picture = generic_border_conflicts -> interface/decisions.gfx:352 GFX_decision_cat_picture_generic_border_conflicts; hoi4.exe has GFX_decision_cat_picture_", Some("generic_border_conflicts")),
        StateModifier => l(FullName, "dynamic modifier: icon = {sprite}", "common/dynamic_modifiers/*.txt: 375 of 377 icon values are full GFX_ names (interface/countrystateview.gfx:750 GFX_modifiers_tur_kemalist_loyalties)", None),
        SpecialProjectIcon => l(FullName, "special project: icon = {sprite}", "common/special_projects/projects/air_projects.txt:1071 icon = GFX_sp_air_axial_jet_engine", None),
        Raid => l(EngineKey, "name the raid type {asset} (the map icon is looked up as GFX_raid_type_icon_<raid type>), or write custom_map_icon = {sprite}", "common/raids/_documentation.md:22 and :232 (automatic lookup GFX_raid_type_icon_ + raid type) -> interface/military_raids/military_raids.gfx:281 GFX_raid_type_icon_airfield_raid", Some("airfield_raid")),
        MioDepartment => l(FullName, "military industrial organization: icon = {sprite}", "common/military_industrial_organization/organizations/00_generic_organization.txt:5128 icon = GFX_generic_mio_department_icon_air_transport_production", None),
        MioTrait => l(FullName, "organization trait: icon = {sprite}", "interface/military_industrial_organization/industrial_organization_policies_and_traits_icons.gfx:126 GFX_generic_mio_trait_icon_ap_attack, named in full by trait icon values", None),
        MioPolicy => l(FullName, "organization policy: icon = {sprite}", "common/military_industrial_organization/policies/_general_policies.txt:77 icon = GFX_idea_eng_spirit_of_the_industrial_revolution", None),
        BopSide => l(FullName, "balance of power side: icon = {sprite} (the standard stage). The improved stage is the same name with _improved before _side, set where the side is strengthened: gfx = GFX_bop_<name>_improved_side", "common/bop/DEN.txt:275 icon = GFX_bop_DEN_annexation_side, and :361 gfx = GFX_bop_DEN_annexation_improved_side; interface/powerbalanceview.gfx:283 registers both", None),
        Medal => l(FullName, "unit medal: icon = GFX_medal_icon_{asset} with frame = 1 (the game also loads GFX_medal_icon_{asset}_large)", "common/unit_medals/00_default.txt:41 icon = \"GFX_medal_icon_nor\" with frame = 1; interface/medals.gfx:247 GFX_medal_icon_eng and :253 GFX_medal_icon_eng_large: each of the 21 GFX_medal_icon_* sprites has a _large twin, and no .gui names one", Some("eng")),
        AgencyUpgrade => l(FullName, "intelligence agency upgrade: picture = {sprite}", "common/intelligence_agency_upgrades/intelligence_agency_upgrades.txt:73 picture = GFX_agency_airforce_department", None),
        OperationIcon => l(FullName, "operation: icon = {sprite} and map_icon = {sprite}_map (the 48x48 map icon is written with the card)", "common/operations/00_operations.txt:1915 icon = GFX_operations_steal_blueprints and :1916 map_icon = GFX_operations_steal_blueprints_map -> interface/lar_operations.gfx:52 and :163 (85x85 and 48x48)", Some("steal_blueprints")),
        OperationPicture => l(FullName, "operation phase: picture = {sprite}", "common/operation_phases/lar_historical_operations.txt:47 picture = GFX_phase_bruneval_attack -> interface/lar_operations.gfx:187 GFX_phase_infiltrate_military_bribe (210x176)", Some("infiltrate_military_bribe")),
        CommanderTrait | PersonalTrait => l(EngineKey, "name the unit leader trait {asset} in common/unit_leader (its icon is GFX_trait_<trait key>)", "common/unit_leader/*.txt: 189 of 196 leader traits have GFX_trait_<key>; traits have no icon field; hoi4.exe has GFX_trait_; interface/aat_traits.gfx:10 GFX_trait_jaeger", Some("jaeger")),
        EquipmentModuleIcon => l(EngineKey, "name the equipment module {asset} in common/units/equipment/modules (its designer icon is GFX_EMI_<module key>, or GFX_EMI_<module gfx> when no sprite has the key)", "interface/equipmentdesignermoduleicons.gfx:6 naming rule \"GFX_EMI_\" MODULE_KEY, and common/units/equipment/modules/00_tank_modules.txt:782 tank_anti_air_cannon -> interface/tank_modules_icons.gfx:5 GFX_EMI_tank_anti_air_cannon", Some("tank_anti_air_cannon")),
        TankBlueprint => l(FullName, "a .gui window in interface/equipmentdesigner named equipment_designer_<equipment type or archetype>, size 508x248, with an iconType named equipment_image_overlay whose spriteType is \"{sprite}\" at x 0 and y 0, and a containerWindowType named module_slots whose turret_type_slot@highlight, main_armament_slot@highlight and suspension_type_slot@highlight windows show the GFX_TM_ slot sprites (the game picks the window by equipment type, then archetype, with an optional _<TAG>)", "interface/equipmentdesigner/_documentation.info:7 window lookup order, and interface/equipmentdesigner/tanks/tank_chassis_light_tank.gui:3 equipment_designer_light_tank_chassis and :10 spriteType = \"GFX_TC_light_tank_chassis\" -> interface/tank_modules_blueprint_overlay.gfx:8 (508x248)", Some("light_tank_chassis")),
        AirframeBlueprint => l(FullName, "a .gui window in interface/equipmentdesigner named equipment_designer_<airframe type>, size 508x248, with an iconType named equipment_image_overlay whose spriteType is \"{sprite}\" at x 0 and y 0", "interface/equipmentdesigner/planes/plane_blueprints_generic.gui:6 equipment_designer_small_plane_airframe_0 and :12 spriteType = \"GFX_TC_small_plane_airframe_0\" -> interface/plane_modules_blueprint_overlay.gfx (508x248)", Some("small_plane_airframe_0")),
        ShipModulePiece => l(FullName, "an iconType named image whose spriteType is \"{sprite}\", at the mount's x position and y 0, in a module window of the hull's .gui, and the @highlight sprite in the module's @highlight window at the same x", "interface/equipmentdesigner/ships/ship_hull_light.gui:41 spriteType = \"GFX_SM_light_hull_light_battery\" position = { x=360 y=0 } -> interface/equipmentdesignermodules.gfx GFX_SM_light_hull_light_battery (36x248) and GFX_SM_light_hull_light_battery@highlight", Some("light_hull_light_battery")),
        ShipHullTopview => l(FullName, "a .gui window in interface/equipmentdesigner named equipment_designer_<hull archetype>, size 512x260, with an iconType named equipment_image whose spriteType is \"{sprite}\" at x 0 and y 0, and a containerWindowType named module_slots that places the module pieces", "interface/equipmentdesigner/ships/ship_hull_light.gui:7 equipment_designer_ship_hull_light with spriteType = \"GFX_SD_tv_light\" -> interface/equipmentdesignerview.gfx:97 (508x248)", Some("light")),
        Doctrine => l(FullName, "doctrine: icon = {sprite}", "common/doctrines/subdoctrines/land/combat_support_subdoctrines.txt:282 icon = GFX_doctrine_air_cavalry_medium", None),
        GameRuleIcon => l(FullName, "game rule option: icon = {sprite}", "common/game_rules/00_game_rules.txt:305 icon = \"GFX_coups\" -> interface/game_rules.gfx:12 GFX_coups (29x30); the 17 sprites of interface/game_rules.gfx are named in full by option icons", None),
        IdeologyIcon => l(EngineKey, "name the ideology group {asset} in common/ideologies (its icon is GFX_ideology_<ideology group>_group, and GFX_ideology_unknown when there is none)", "interface/countrypoliticsview.gfx:503 GFX_ideology_communism_group, :498 GFX_ideology_neutrality_group, :508 GFX_ideology_fascism_group and :513 GFX_ideology_democratic_group for the four groups of common/ideologies/00_ideologies.txt; hoi4.exe holds the strings GFX_ideology_ and _group and GFX_ideology_unknown", Some("communism")),
        Texticon => l(FullName, "text: \u{a3}{asset}_texticon (the pound sign, the sprite name without GFX_, and the pound sign again) wherever the text should show the icon", "localisation/english: SUPPLYMODE_TOOLTIP_CAPITAL_NODE_SUPPLY_CAP uses \u{a3}supply_texticon\u{a3} -> interface/texticons.gfx GFX_supply_texticon; all 455 sprites of that file carry legacy_lazy_load = no", None),
        LoadingScreen => l(FileName, "add a background entry named load_{asset} with an empty block as its value to a file in common/frontend/backgrounds (the game loads gfx/loadingscreens/load_{asset}.dds by file name, and the small picture is GFX_load_{asset}_small)", "common/frontend/backgrounds/base_backgrounds.txt:83 load_1 = {} and its header: the dds file lives in gfx/loadingscreens and a sprite named GFX_<key>_small is needed for the small icon; interface/small_background.gfx:3 GFX_load_1_small (192x144)", None),
        EquipmentArchetype => l(EngineKey, "name the equipment archetype {asset} (its picture is GFX_archetype_<archetype key>_medium)", "interface/Technologies.gfx:76 GFX_archetype_armored_car_equipment_medium -> gfx/interface/archetypes/archetype_armored_car_equipment.dds (47x32); 23 sprites named GFX_archetype_<key>_medium", Some("armored_car_equipment")),
        AcePortrait => l(EngineKey, "no script: the game picks GFX_{asset} for the ace it names (GFX_<TAG>_ace_<Name_Surname> for a named ace, GFX_<TAG>_ace_m_<n> or _f_<n> for random ones of a country, GFX_ace_m_<n> or _f_<n> for any country)", "interface/aces.gfx:1-10 (the file's own rules: a sprite that matches the ace's name and surname wins, else a random one from 0 up, _m_ and _f_ for the sexes) and :368 GFX_AUS_ace_Walter_Nowotny; hoi4.exe holds GFX_ace_ and GFX_ace_none", Some("ace_m_0")),
        ReportEvent | NewsEvent => l(FullName, "event: picture = {sprite}", "events/*.txt: 830 of 833 picture values are full GFX_ names (interface/eventpictures.gfx:14 GFX_news_event_polish_army)", None),
        Technology => l(EngineKey, "name the technology {asset} (its picture is GFX_<technology key>_medium). The picture alone does not put the technology in the tech tree: it needs a box in a tree, either a path from an existing vanilla technology (which needs a mod copy of that vanilla technology file under common/technologies) or the mod's own gridbox in a copy of interface/countrytechtreeview.gui (vanilla names its gridboxes like tech_support_tree). Without one the game logs \"Found no grid box for tech <technology key>\" and never draws the technology, whatever its x and y are. This tool writes neither", "interface/Technologies.gfx:183 GFX_infantry_weapons_medium for technology infantry_weapons; 429 of 552 technologies have GFX_<key>_medium; hoi4.exe pairs tech_icon with _medium", Some("infantry_weapons")),
        Achievement => l(FileName, "name the achievement {asset} in common/achievements.txt (the game loads gfx/achievements/<key>.dds, _grey.dds and _not_eligible.dds)", "gfx/achievements: 292 achievement keys have <key>.dds, <key>_grey.dds and (291) <key>_not_eligible.dds; no .gfx registers them", None),
        LeaderPortrait | CommanderPortrait | OperativePortrait | ScientistPortrait => l(FullName, "character portraits: large = {sprite}", "common/characters/*.txt: 2,045 of 2,047 large values are full GFX_ names (interface/_scientists_portraits.gfx:7 GFX_portrait_AST_lawrence_wackett)", None),
        AdvisorCard => l(FullName, "character portraits: small = {sprite} (in the civilian or army block of the advisor)", "common/characters/*.txt: all 2,887 small values are full GFX_ names (interface/ideas.gfx:6562 GFX_portrait_ETH_amha_selassie_small)", None),
        Flag => l(FileName, "no script: the game loads gfx/flags/<TAG>[_ideology].tga and the medium and small copies by file name", "gfx/flags, gfx/flags/medium, gfx/flags/small (82x52, 41x26, 10x7)", None),
        CounterLarge => l(EngineKey, "name the sub-unit {asset} in common/units (the battalion icon is GFX_unit_<sub-unit key>_icon_medium)", "interface/subuniticons.gfx:81 GFX_unit_engineer_icon_medium for sub-unit engineer, whose sprite is infantry (common/units/engineer.txt:4): the key, not sprite, names the icon; 100 sub-units whose sprite differs from the key all have GFX_unit_<key>_icon_medium; hoi4.exe has GFX_unit_ and _icon_medium", Some("engineer")),
        CounterSmall => l(EngineKey, "name the sub-unit {asset} in common/units (the on-map counter is GFX_unit_<sub-unit key>_icon_medium_white, the tooltip text icon GFX_unit_<sub-unit key>_icon_small)", "interface/subuniticons.gfx:201 GFX_unit_infantry_icon_medium_white (noOfFrames = 2); interface/texticons.gfx:953 GFX_unit_infantry_icon_small (noOfFrames = 2); hoi4.exe has _icon_medium_white and builds unit_<key>_icon_small| text icons for sub-unit tooltips", Some("infantry")),
        DivisionEmblem => l(Numbered, "no script: the player picks symbol {n} in the division designer (GFX_div_templ_{n}_large and GFX_div_templ_{n}_small)", "interface/subuniticons.gfx:318 GFX_div_templ_0_large to :418 GFX_div_templ_121_large and :425 GFX_div_templ_0_small; numbers 0-43 and 65-121 (a gap at 44-64); hoi4.exe has GFX_div_templ_ and _large", Some("0")),
        Building => l(FullName, "landmark building: special_icon = GFX_{asset}_icon_small (the raid window shows the large GFX_{asset}_icon). The building also needs an entity: add an entry named building_<building key> under gfx/entities (the key is the building's name in common/buildings), or the game logs \"Building <building key> doesn't have an entity\" and the landmark cannot be placed. Vanilla names the entity building_landmark_eiffel_tower for the building landmark_eiffel_tower (gfx/entities/landmarks.asset, with its mesh in landmarks.gfx), and also defines building_landmark_eiffel_tower_destroyed. This tool does not write entities", "common/buildings/01_landmark_buildings.txt:134 special_icon = GFX_eiffel_tower_icon_small -> interface/buildings/landmarks.gfx:144; the large GFX_eiffel_tower_icon is at :7 under '# Big Icons in Raid Window #' and no file names it; gfx/entities/landmarks.asset:134 name = \"building_landmark_eiffel_tower\" is the entity of the building landmark_eiffel_tower", Some("eiffel_tower")),
        FactionLogo => l(FullName, "faction: icon = {sprite} (the game also loads {sprite}_miniature)", "common/factions/templates/allies.txt:30 icon = GFX_faction_icon_allies; interface/factions/factions.gfx:20 GFX_faction_logo_axis and :175 GFX_faction_logo_axis_miniature: all 31 logos have a 32x32 _miniature and hoi4.exe has the string _miniature", Some("axis")),
        AgencyLogo => l(FullName, "intelligence agency: picture = {sprite}", "common/intelligence_agencies/00_intelligence_agencies.txt:719 picture = GFX_intelligence_agency_logo_AFG_communism (noOfFrames = 2)", None),
        ModifierStatIcon => l(FullName, "a .gui element: spriteType = \"{sprite}\"", "interface/unitleaderwindow.gui:468 spriteType = \"GFX_MODIFIER_SUPPLY_CONSUMPTION_FACTOR\" -> interface/countryarmyview.gfx:173; hoi4.exe builds no GFX_MODIFIER_ name, and all 159 vanilla ones are upper case", Some("supply_consumption_factor")),
        GuiTexture => l(FullName, "a .gui element: spriteType = \"{sprite}\"", "interface/*.gui name sprites in full", None),
        SuperEvent => l(FullName, "the mod's super event window: spriteType = \"{sprite}\"", "no vanilla super events; a mod's .gui names the sprite in full", None),
        InterfaceSkin => l(FullName, "no script: the piece is written over vanilla's own texture, which vanilla's sprites already draw", "interface/core.gfx GFX_tiled_window textureFile gfx/interface/tiles/tiled_window.dds: a mod file at the same path replaces it", None),
        ModelReference => l(FullName, "no script: a model reference is the input picture for a 3D tool (Meshy image-to-3D), never loaded by the game", "not game art: no vanilla file, sprite or script uses it", None),
        AnimBlendGlow | AnimBlendKeyframes | AnimScroll | AnimSpin => l(FullName, "a .gui iconType: spriteType = \"{sprite}\" (a frameAnimatedSpriteType plays when the element is shown)", "interface/alerts.gfx:16 GFX_yellow_alert_glow (noOfFrames = 2, buttonstate_blendframes.lua) and interface/leadergroups.gfx:46 GFX_defending_icon_anim_strip (noOfFrames = 20) are named in full by .gui elements", None),
    }
}

/// How many vanilla sprites of each family's name pattern carry `legacy_lazy_load = no`, as (family, with the line,
/// all). Measured on HOI4 1.19.5.0 with all DLC (`interface/**/*.gfx` and `dlc/*/interface/**/*.gfx`, 25,769
/// sprites of which 4,840 have the line, counting every `*SpriteType` block by its `name`). The install writes the
/// line wherever vanilla uses it for most of a family's sprites: only the text icon (201 of 201) and the focus
/// `_shine` companion (2,930 of 2,930, written by [`crate::recipes::focus_shine`]), and on HOI4 1.20.1.0 the designer
/// blueprints (`GFX_TC_`, 81 of 81 tanks and 290 of 290 planes), the tank slot highlights (`GFX_TM_`, 404 of 404)
/// and the module icon (`GFX_EMI_`, 249 of 250). Every other family is below 1%
/// (focus 46 of 3,070, national spirit and idea 2 of 3,742, trait 20 of 231, technology 6 of 2,892) or has none.
pub const VANILLA_LEGACY_LAZY_LOAD: &[(&str, u32, u32)] = &[
    ("focus", 46, 3070),
    ("focus_shine", 2930, 2930),
    ("idea_spirit, idea_concern, advisor_card, officer_corps_spirit (GFX_idea_)", 2, 3742),
    ("decision", 1, 381),
    ("decision_category_icon", 0, 112),
    ("decision_category_picture", 0, 105),
    ("state_modifier", 0, 108),
    ("special_project_icon", 0, 116),
    ("raid", 0, 25),
    ("mio_department", 0, 301),
    ("mio_trait", 0, 47),
    ("mio_policy", 0, 20),
    ("bop_side", 0, 107),
    ("medal", 0, 42),
    ("agency_upgrade", 2, 36),
    ("operation_icon", 0, 71),
    ("operation_picture", 0, 75),
    ("commander_trait, personal_trait", 20, 231),
    ("doctrine", 2, 118),
    ("report_event", 0, 597),
    ("news_event", 0, 283),
    ("technology", 6, 2892),
    ("portraits (leader, commander, operative, scientist)", 0, 2738),
    ("counter_large", 0, 183),
    ("counter_small (on-map)", 0, 133),
    ("counter_small text icon", 201, 201),
    ("division_emblem large", 0, 122),
    ("division_emblem small", 0, 122),
    ("building (landmark big)", 0, 28),
    ("building (landmark small)", 0, 24),
    ("faction_logo", 0, 29),
    ("faction_logo miniature", 0, 29),
    ("agency_logo", 0, 72),
    ("modifier_stat_icon", 0, 47),
    ("equipment_module_icon (GFX_EMI_, 1.20.1.0)", 249, 250),
    ("equipment_module_icon (GFX_SMI_, 1.20.1.0)", 0, 154),
    ("tank_blueprint (1.20.1.0)", 81, 81),
    ("tank_blueprint slot highlights (GFX_TM_, 1.20.1.0)", 404, 404),
    ("airframe_blueprint (1.20.1.0)", 290, 290),
    ("ship_module_piece and its @highlight (GFX_SM_, 1.20.1.0)", 0, 246),
    ("ship_hull_topview (1.20.1.0)", 0, 6),
];

/// One box of the tech tree a technology picture is sized for. The game picks the box from the technology, not
/// from the picture: a technology that enables equipment or sub-units gets the large item of its folder, any
/// other gets the small 72x72 item. Measured on HOI4 1.19.5.0 with all DLC: 549 technologies, 428 with a
/// `GFX_<tech>_medium` sprite whose DDS header was read. Item sizes are the `containerWindowType` sizes in
/// `interface/countrytechtreeview.gui` (`techtree_<folder>_folder_small_item` 72x72, `_folder_item` 183x84 for the
/// infantry, support, armour, NSB armour and both air folders, 204x72 for the naval, artillery, industry and
/// electronics folders). Picture sizes by technology type:
///
/// | type | pictures | dominant size | other sizes |
/// |---|---|---|---|
/// | neither equipment nor sub-units | 237 | 64x64 (138) | 62x62 (38), 60x60 (14), 62x61 (12) |
/// | enables sub-units only | 18 | 64x64 (18) | none |
/// | enables equipment, 183x84 item | 114 | 146x54 (25) | 64x64 (20), 173x77 (12), 131x52 (5), 123x38 (3) |
/// | enables equipment, 204x72 item | 64 | 285x56 (39) | 64x64 (5), 249x54 (4), 306x56 (2), 286x54 (2) |
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TechBox {
    /// Stable id of the option.
    pub key: &'static str,
    /// Canvas of the picture.
    pub canvas: [u32; 2],
    /// Size of the tree item the game draws it in.
    pub item: [u32; 2],
    /// Which technologies get this item.
    pub when: &'static str,
}

/// The boxes, the default (`equipment`, vanilla's 146x54 in the 183x84 item) first.
pub const TECH_BOXES: [TechBox; 3] = [
    TechBox {
        key: "equipment",
        canvas: [146, 54],
        item: [183, 84],
        when: "enables equipment or sub-units, in the infantry, support, armour, NSB armour or air folders",
    },
    TechBox { key: "small", canvas: [64, 64], item: [72, 72], when: "enables neither equipment nor sub-units" },
    TechBox { key: "equipment_wide", canvas: [285, 56], item: [204, 72], when: "enables equipment, in the naval, artillery or electronics folders" },
];

/// The sizes of vanilla's equipment archetype pictures (`gfx/interface/archetypes`, 22 files in 21 sizes, HOI4 1.20.1.0),
/// which a plan may pick as its canvas. The picture sits in a box of its own size, and the sizes follow the
/// equipment (a rifle is wide and low, a self-propelled gun nearly square), so a size is chosen per archetype.
pub const ARCHETYPE_CANVASES: [[u32; 2]; 21] = [
    [47, 32],
    [49, 44],
    [57, 30],
    [58, 40],
    [60, 29],
    [60, 49],
    [62, 29],
    [70, 33],
    [70, 40],
    [71, 29],
    [71, 33],
    [72, 40],
    [73, 29],
    [74, 36],
    [81, 23],
    [82, 28],
    [89, 34],
    [90, 40],
    [106, 29],
    [122, 45],
    [144, 29],
];

/// The canvases a technology plan may pick: the three tree boxes of [`TECH_BOXES`] and 131x52, the size of the 1,269
/// tank pictures of the tank designer (`gfx/interface/equipmentdesigner/tanks/designer`, HOI4 1.20.1.0) that a
/// pool of `gfx/interface/equipmentdesigner/graphic_db` lists by sprite name, as it lists vanilla's own technology
/// pictures (`GFX_GER_basic_light_tank_medium`).
pub const TECHNOLOGY_CANVASES: [[u32; 2]; 4] = [TECH_BOXES[0].canvas, TECH_BOXES[1].canvas, TECH_BOXES[2].canvas, [131, 52]];

/// The canvases a module icon plan may pick besides 56x42: the ship modules' 76x42 (135 files) and 70x43 (57 files).
pub const MODULE_ICON_CANVASES: [[u32; 2]; 2] = [[76, 42], [70, 43]];

/// The canvases of [`TECH_BOXES`].
pub const TECH_BOX_CANVASES: [[u32; 2]; 3] = [TECH_BOXES[0].canvas, TECH_BOXES[1].canvas, TECH_BOXES[2].canvas];

/// The box a technology canvas is sized for, as a sentence for the install note. The game picks the box from
/// the technology (equipment or sub-units, and its folder), not from the picture.
pub fn tech_box_note(canvas: [u32; 2]) -> String {
    let mut s = match TECH_BOXES.iter().find(|b| b.canvas == canvas) {
        Some(b) => format!(
            "This picture is {}x{}, sized for the {}x{} tech tree item that a technology gets when it {}.",
            canvas[0], canvas[1], b.item[0], b.item[1], b.when
        ),
        None if canvas == [131, 52] => "This picture is 131x52, the size of the tank designer's tank pictures: list its sprite in an icons pool of a file in gfx/interface/equipmentdesigner/graphic_db (see that folder's _documentation.info) for a chassis or tank type. In a tech tree it is not one of vanilla's item sizes.".to_string(),
        None => format!("This picture is {}x{}, which is not one of vanilla's tech tree item sizes.", canvas[0], canvas[1]),
    };
    s.push_str(" The game picks the item from the technology, not from the picture: one that enables equipment or sub-units gets the large item of its folder (183x84 or 204x72), any other gets the small 72x72 item. A picture wider than its item overflows it. Make the picture with the canvas option that matches the technology (equipment 146x54, small 64x64, equipment_wide 285x56).");
    s
}

/// A companion image the game looks up next to the main sprite, derived from the main art at processing time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DerivedCompanion {
    /// Companion key in the processed record and on the final file.
    pub key: &'static str,
    /// How it is made.
    pub kind: DeriveKind,
    /// Canvas of one frame.
    pub frame: [u32; 2],
    /// Frames in the strip.
    pub frames: u32,
    /// Minimum transparent margin the companion is checked for.
    pub margin: u32,
    /// Folder pattern, or `None` for the main file's folder.
    pub folder: Option<&'static str>,
    /// File name pattern without extension (`{prefix}`, `{asset}`).
    pub file: &'static str,
    /// Sprite name pattern (`{asset}`, `{n}`).
    pub sprite: &'static str,
    /// Whether the companion's sprite carries `legacy_lazy_load = no`. Vanilla's text icons all do (see
    /// [`VANILLA_LEGACY_LAZY_LOAD`]) and one without it draws as a blank in the division tooltip.
    pub legacy_lazy_load_no: bool,
}

impl DerivedCompanion {
    /// Width and height of the whole strip.
    pub fn strip(&self) -> [u32; 2] {
        [self.frame[0] * self.frames.max(1), self.frame[1]]
    }
}

/// The companions of a family at a frame canvas. A landmark made at the small 32x32 frame is itself the small
/// sprite and has none.
pub fn derived_companions(family: Family, canvas: [u32; 2]) -> Vec<DerivedCompanion> {
    let c = |key, kind, frame, frames, margin, folder, file, sprite| DerivedCompanion {
        key,
        kind,
        frame,
        frames,
        margin,
        folder,
        file,
        sprite,
        legacy_lazy_load_no: matches!(kind, DeriveKind::TextIcon | DeriveKind::SlotTurret | DeriveKind::SlotGun | DeriveKind::SlotSuspension),
    };
    match family {
        Family::CounterSmall => vec![c(
            "text_icon",
            DeriveKind::TextIcon,
            [30, 12],
            2,
            0,
            Some("gfx/texticons/{feature_slug}"),
            "unit_{asset}_icon_small",
            "GFX_unit_{asset}_icon_small",
        )],
        Family::DivisionEmblem => vec![c(
            "small",
            DeriveKind::SmallEmblem,
            [30, 12],
            1,
            0,
            Some("gfx/interface/counters/division_templates_small/{feature_slug}"),
            "{prefix}{asset}",
            "GFX_div_templ_{n}_small",
        )],
        Family::FactionLogo => {
            vec![c("miniature", DeriveKind::Miniature, [32, 32], 1, 0, None, "{prefix}{asset}_miniature", "GFX_faction_logo_{asset}_miniature")]
        }
        Family::Building if canvas == [64, 64] => {
            vec![c("small", DeriveKind::LandmarkSmall, [32, 32], 2, 0, None, "{prefix}{asset}_small", "GFX_{asset}_icon_small")]
        }
        Family::LoadingScreen => {
            vec![c("small", DeriveKind::TenthSize, [192, 144], 1, 0, None, "{prefix}{asset}_small", "GFX_{prefix}{asset}_small")]
        }
        // vanilla gives every chassis its own turret, gun and suspension highlight, drawn over its blueprint (404
        // GFX_TM_ sprites of interface/tank_modules_blueprint_overlay.gfx, all with legacy_lazy_load = no); the
        // armour and engine highlights are the same short pointer lines on every chassis and are reused
        Family::TankBlueprint => vec![
            c("turret_slot", DeriveKind::SlotTurret, canvas, 1, 0, None, "{prefix}{asset}_turret", "GFX_TM_{asset}_turret_type_slot"),
            c("gun_slot", DeriveKind::SlotGun, canvas, 1, 0, None, "{prefix}{asset}_gun", "GFX_TM_{asset}_main_armament_slot"),
            c("suspension_slot", DeriveKind::SlotSuspension, canvas, 1, 0, None, "{prefix}{asset}_suspension", "GFX_TM_{asset}_suspension_type_slot"),
        ],
        // every GFX_SM_ piece has an @highlight twin of its own size (interface/equipmentdesignermodules.gfx)
        Family::ShipModulePiece if canvas[0] > 0 => {
            vec![c("highlight", DeriveKind::PieceHighlight, canvas, 1, 0, None, "{prefix}{asset}@highlight", "GFX_SM_{asset}@highlight")]
        }
        Family::Medal => vec![c("small", DeriveKind::HalfSize, [28, 42], 1, 1, None, "{prefix}{asset}_small", "GFX_medal_icon_{asset}")],
        Family::OperationIcon => vec![c(
            "map",
            DeriveKind::MapMedallion,
            [48, 48],
            1,
            0,
            Some("gfx/interface/operations/{feature_slug}/map"),
            "{asset}_map",
            "GFX_operations_{asset}_map",
        )],
        Family::OperationPicture => vec![c(
            "small",
            DeriveKind::PhaseSmall,
            [59, 58],
            1,
            0,
            Some("gfx/interface/operations/{feature_slug}/phases_small"),
            "{prefix}{asset}_small",
            "GFX_phase_{asset}_small",
        )],
        _ => Vec::new(),
    }
}

/// True for a companion that highlights one part of its main drawing (a tank slot), so it fills only that part.
pub fn is_part_highlight(kind: DeriveKind) -> bool {
    matches!(kind, DeriveKind::SlotTurret | DeriveKind::SlotGun | DeriveKind::SlotSuspension)
}

/// The derived companion of a family with this key, if any (at any canvas).
pub fn derived_companion(family: Family, key: &str) -> Option<DerivedCompanion> {
    [[64, 64], [0, 0]].iter().flat_map(|c| derived_companions(family, *c)).find(|d| d.key == key)
}

/// Highest division template symbol number vanilla 1.19.5.0 registers (`interface/subuniticons.gfx:418`).
pub const VANILLA_DIV_TEMPLATE_MAX: u32 = 121;

/// Every division template symbol number registered in a `.gfx` text (`GFX_div_templ_<n>_large` or `_small`,
/// without case). Comments are ignored.
pub fn div_template_numbers(gfx_text: &str) -> Vec<u32> {
    const KEY: &str = "gfx_div_templ_";
    let mut out = Vec::new();
    for line in gfx_text.lines() {
        let code = line.split('#').next().unwrap_or("").to_ascii_lowercase();
        let mut rest = code.as_str();
        while let Some(at) = rest.find(KEY) {
            let after = &rest[at + KEY.len()..];
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            let tail = &after[digits.len()..];
            if !digits.is_empty() && (tail.starts_with("_large") || tail.starts_with("_small")) {
                if let Ok(n) = digits.parse() {
                    out.push(n);
                }
            }
            rest = after;
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The number a new division template symbol takes: one past the highest of vanilla's numbers and every number
/// already taken (by the mod's `.gfx` files or by earlier installs). Vanilla's gap at 44-64 is never reused, so a
/// mod symbol never shadows a number the game may still reserve.
pub fn next_div_template_number(vanilla_max: u32, taken: impl IntoIterator<Item = u32>) -> u32 {
    taken.into_iter().fold(vanilla_max, u32::max) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_family_has_a_lookup_with_evidence_and_script_text() {
        for f in Family::ALL.iter().copied() {
            let l = lookup_of(f);
            assert!(l.evidence.len() > 20, "{f}");
            assert!(!l.script.is_empty(), "{f}");
            if matches!(l.kind, LookupKind::ShortKey | LookupKind::EngineKey | LookupKind::Numbered) {
                assert!(l.vanilla_example.is_some(), "{f}: a built name needs a vanilla example for the game test");
            }
        }
    }

    #[test]
    fn companions_have_whole_strips_and_known_keys() {
        assert_eq!(derived_companions(Family::CounterSmall, [30, 12])[0].strip(), [60, 12]);
        assert_eq!(derived_companions(Family::DivisionEmblem, [76, 42])[0].strip(), [30, 12]);
        assert_eq!(derived_companions(Family::FactionLogo, [100, 100])[0].strip(), [32, 32]);
        assert_eq!(derived_companions(Family::Building, [64, 64])[0].strip(), [64, 32]);
        assert!(derived_companions(Family::Building, [32, 32]).is_empty(), "the small landmark is itself the small sprite");
        assert_eq!(derived_companions(Family::Medal, [56, 84])[0].strip(), [28, 42]);
        assert_eq!(derived_companions(Family::OperationIcon, [85, 85])[0].strip(), [48, 48]);
        assert!(derived_companions(Family::Focus, [100, 88]).is_empty());
        assert_eq!(derived_companion(Family::Building, "small").map(|d| d.frames), Some(2));
        assert!(derived_companion(Family::Focus, "small").is_none());
    }

    #[test]
    fn tech_boxes_follow_vanillas_measured_sizes() {
        assert_eq!(TECH_BOXES[0].canvas, [146, 54], "the default stays vanilla's 146x54 for the 183x84 item");
        assert_eq!(TECH_BOX_CANVASES, [[146, 54], [64, 64], [285, 56]]);
        assert!(tech_box_note([64, 64]).contains("72x72") && tech_box_note([64, 64]).contains("neither equipment nor sub-units"));
        assert!(tech_box_note([285, 56]).contains("204x72") && tech_box_note([146, 54]).contains("183x84"));
        assert!(tech_box_note([146, 54]).contains("The game picks the item from the technology"));
    }

    #[test]
    fn only_the_text_icon_and_slot_companions_write_legacy_lazy_load() {
        for f in Family::ALL.iter().copied() {
            for canvas in [[64, 64], [0, 0]] {
                for d in derived_companions(f, canvas) {
                    assert_eq!(d.legacy_lazy_load_no, d.key == "text_icon" || d.key.ends_with("_slot"), "{f} {}", d.key);
                }
            }
        }
        // the measurement behind it: the line is vanilla's practice (at least half) for the text icon and the shine only
        let majority: Vec<&str> = VANILLA_LEGACY_LAZY_LOAD.iter().filter(|(_, with, all)| with * 2 > *all).map(|(n, _, _)| *n).collect();
        assert_eq!(
            majority,
            vec![
                "focus_shine",
                "counter_small text icon",
                "equipment_module_icon (GFX_EMI_, 1.20.1.0)",
                "tank_blueprint (1.20.1.0)",
                "tank_blueprint slot highlights (GFX_TM_, 1.20.1.0)",
                "airframe_blueprint (1.20.1.0)"
            ]
        );
    }

    #[test]
    fn division_template_numbers_are_read_and_the_next_one_follows_the_highest() {
        let text = "spriteTypes = {\n\tspriteType = { name = \"GFX_div_templ_0_large\" }\n\tspriteType = { name = \"gfx_DIV_TEMPL_130_small\" }\n\t# spriteType = { name = \"GFX_div_templ_999_large\" }\n\tspriteType = { name = \"GFX_div_templ_7_medium\" }\n\tspriteType = { name = \"GFX_div_templ_x_large\" }\n}\n";
        assert_eq!(div_template_numbers(text), vec![0, 130]);
        assert_eq!(next_div_template_number(VANILLA_DIV_TEMPLATE_MAX, []), 122);
        assert_eq!(next_div_template_number(VANILLA_DIV_TEMPLATE_MAX, [5, 44, 130]), 131);
        assert_eq!(next_div_template_number(VANILLA_DIV_TEMPLATE_MAX, [121]), 122);
    }
}
