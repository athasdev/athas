//! A sidebar resource being dragged (`sidebar-resource-drag.ts`): a pull request, issue, run,
//! release, deployment, commit or diff from the git and GitHub sidebars. Dropped on an editor
//! group it opens there; dropped on the agent composer it goes along as context.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Window};

use crate::IconName;

/// A git worktree (`git-worktree`): dropped on an editor group it opens as the project, dropped
/// on the agent composer its folder goes along as context; `id` is its path.
pub const WORKTREE_KIND: &str = "git-worktree";

/// The tab it opens (`workspace::TabItem::Resource`) and the label the drag shows.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedResource {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub label: SharedString,
    pub icon: IconName,
}

impl DraggedResource {
    pub fn new(kind: impl Into<String>, id: impl Into<String>, title: impl Into<String>, label: impl Into<SharedString>, icon: IconName) -> Self {
        Self { kind: kind.into(), id: id.into(), title: title.into(), label: label.into(), icon }
    }

    /// The view GPUI draws under the pointer.
    pub fn preview(&self, cx: &mut App) -> Entity<DraggedResourcePreview> {
        let resource = self.clone();
        cx.new(|_| DraggedResourcePreview(resource))
    }
}

pub struct DraggedResourcePreview(DraggedResource);

impl Render for DraggedResourcePreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::drag_preview(self.0.label.clone(), Some(self.0.icon), cx)
    }
}
