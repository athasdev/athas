//! The workbench's shared controls, drawn the way `src/ui` draws them in the web workbench.

mod assets;
pub mod scale;
pub mod avatar;
mod badge;
mod breadcrumb;
mod button;
pub mod caret;
mod card;
mod checkbox;
mod controls;
mod dialog;
mod disclosure;
mod dropdown;
mod empty_state;
mod field;
mod icon;
pub mod image_kinds;
pub mod inspect;
mod item;
mod kbd;
mod link;
mod list;
mod loading;
mod menu;
mod message;
mod native_menu;
pub mod metrics;
pub mod occlusion;
pub mod orb;
mod number_input;
mod pane;
mod popover;
mod progress;
mod questionnaire;
mod resource_drag;
mod scroll_area;
mod scroll_fade;
mod select;
mod step_slider;
mod surfaces;
mod switch;
mod tab;
pub mod text_area;
pub mod text_input;
pub mod text_selection;
mod tooltip;
mod transition;
pub mod typography;

pub use assets::{Assets, load_fonts};
pub use avatar::{Avatar, Person};
pub use badge::{Badge, Marker, MarkerVariant, StatusDot, Tone};
pub use breadcrumb::{Breadcrumb, PathBreadcrumb};
pub use button::{Button, ButtonSize, ButtonTone, ButtonVariant, Plane};
pub use card::{Alert, AlertVariant, Card, CardHeader, CardLayout, CardPlane, CardVariant, ErrorText, card_content, card_footer, quiet_note};
pub use checkbox::{Checkbox, CheckboxSize};
pub use controls::{
    ButtonGroup, ButtonGroupSeparator, ButtonGroupVariant, ChoiceCard, ChoiceCardSize, ChoiceCards, Menubar, Tabs, TabsSize, TabsTrigger, Toggle, ToggleSize,
    ToggleTone, ToggleVariant,
};
pub use disclosure::{Accordion, AccordionItem, AccordionTrigger, Collapsible, DISCLOSURE_MOTION, disclosure, disclosure_body, disclosure_chevron, disclosure_frame};
pub use dialog::{AlertAction, AlertDialog, ConfirmOptions, Dialog, DialogLayout, DialogSize, PromptDialog, focus_ring};
pub use dropdown::{DropdownAlign, DropdownMenu};
pub use empty_state::EmptyState;
pub use field::{Field, FieldOrientation, FieldSeparator, InputGroup, InputGroupVariant, Label, Separator, input_group_text};
pub use icon::{Icon, IconName, IconSize};
pub use item::{GroupedSection, GroupedSectionVariant, Item, ItemMedia, ItemSize, ItemVariant, item_group};
pub use kbd::{Kbd, shortcut_text};
pub use link::{OpenOutbound, outbound};
pub use list::{FolderRow, SectionHeader, SectionLabel, SidebarListItem, SidebarListItemTone, sidebar_hover_fill, sidebar_row};
pub use loading::{Shimmer, Skeleton, Spinner, ThinkingOrb, ThinkingOrbState, shimmer_band};
pub use menu::{CloseSubmenu, Menu, MenuAction, MenuEntry, MenuItem, MenuItemTone, MenuQuerySource, MenuSize, overlay_max_height, overlay_max_width, OpenMenu};
pub use message::{Attachment, AttachmentState, Message, ResourceSection, ResourceSummary, message_action};
pub use number_input::{NumberInput, NumberInputEvent};
pub use occlusion::occluder;
pub use pane::{PaneTitle, PanelHeader, framed_pane, island, overlay_surface, pane_actions, pane_header, shell};
pub use popover::{Popover, PopoverHeader, anchored_overlay};
pub use progress::{Progress, ProgressCircle, ProgressTone, ToggleGroup, ToggleOption};
pub use questionnaire::{Questionnaire, QuestionnaireChoice, QuestionnaireEvent, QuestionnaireQuestion};
pub use resource_drag::{DraggedResource, DraggedResourcePreview, WORKTREE_KIND};
pub use scroll_area::{AlwaysShowScrollbars, ScrollArea, Scrollbar, WithScrollbar, with_scrollbar, with_scrollbar_on};
pub use scroll_fade::{FadePlane, edge_fades, faded_list_scroll, faded_scroll, faded_scroll_x, faded_uniform_scroll, plane_color};
pub use select::{Select, SelectEvent, SelectOption, SelectSearch, SelectVariant, SelectWidth, trigger_inset};
pub use step_slider::{StepSlider, StepSliderStep};
pub use surfaces::{
    BrandMark, HoverCard, Table, TableColumn, TableRow, ViewerErrorState, ViewerLayout, ViewerLoadingState, ViewerState, checkerboard,
};
pub use switch::Switch;
pub use tab::Tab;
pub use text_area::{TextArea, TextAreaEvent, TextAreaHighlighter, TextAreaSpan, TextAreaVariant};
pub use text_input::{InputAppearance, TextInput, TextInputEvent};
pub use text_selection::{EditMenu, Granularity, UnitDrag};
pub use transition::{ENTER_MOTION, PANE_MOTION, Transition, enter};
pub use tooltip::{TOOLTIP_DELAY, Tooltip, TooltipAnchor, TooltipExt, TooltipSide, tooltip_origin};

/// Binds the keys the shared controls use.
pub fn init(cx: &mut gpui::App) {
    bind_keys_once(cx, "text_input", text_input::init);
}

/// The functions that bind each crate's keys, kept so every binding can be made again after the
/// keymap reloads (a new keybinding preset clears all bindings).
#[derive(Default)]
struct KeyBinders(Vec<(&'static str, fn(&mut gpui::App))>);

impl gpui::Global for KeyBinders {}

#[derive(Clone, Copy, Default)]
pub struct SidebarFadePlane(pub gpui::Hsla);

impl gpui::Global for SidebarFadePlane {}

pub fn set_sidebar_fade_plane(cx: &mut gpui::App, color: gpui::Hsla) {
    cx.default_global::<SidebarFadePlane>().0 = color;
}

pub fn sidebar_fade_plane(cx: &gpui::App) -> gpui::Hsla {
    cx.try_global::<SidebarFadePlane>()
        .map(|plane| plane.0)
        .unwrap_or_else(|| theme::ActiveTheme::theme(cx).colors.background)
}

/// Binds a crate's keys the first time it asks, and again whenever the keymap reloads.
pub fn bind_keys_once(cx: &mut gpui::App, owner: &'static str, bind: fn(&mut gpui::App)) {
    let binders = cx.default_global::<KeyBinders>();
    if binders.0.iter().any(|(name, _)| *name == owner) {
        return;
    }
    binders.0.push((owner, bind));
    bind(cx);
}

/// Binds every crate's keys again, after `App::clear_key_bindings`.
pub fn rebind_all(cx: &mut gpui::App) {
    let binders: Vec<fn(&mut gpui::App)> = cx.default_global::<KeyBinders>().0.iter().map(|(_, bind)| *bind).collect();
    for bind in binders {
        bind(cx);
    }
}

pub mod prelude {
    pub use crate::metrics;
    pub use crate::typography::{self, TextStyleExt};
    pub use gpui::prelude::*;
    pub use theme::ActiveTheme;
}
