use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, Window};

#[derive(Clone, Debug)]
pub struct DraggedEntry {
    pub path: PathBuf,
    pub is_dir: bool,
    pub paths: Vec<(PathBuf, bool)>,
    pub location: Option<(u32, Option<u32>)>,
    from_tree: bool,
}

impl DraggedEntry {
    pub fn tree(path: PathBuf, is_dir: bool, paths: Vec<(PathBuf, bool)>) -> Self {
        Self { path, is_dir, paths, location: None, from_tree: true }
    }

    pub fn file(path: &Path) -> Self {
        Self { path: path.to_owned(), is_dir: false, paths: Vec::new(), location: None, from_tree: false }
    }

    pub fn at(mut self, line: u32, column: Option<u32>) -> Self {
        self.location = Some((line, column));
        self
    }

    pub fn can_move(&self) -> bool {
        self.from_tree
    }

    pub fn sources(&self) -> impl Iterator<Item = (&Path, bool)> {
        let single = self.paths.is_empty().then_some((self.path.as_path(), self.is_dir));
        single.into_iter().chain(self.paths.iter().map(|(path, is_dir)| (path.as_path(), *is_dir)))
    }

    pub fn external_paths(&self) -> gpui::ExternalPaths {
        gpui::ExternalPaths(self.sources().map(|(path, _)| path.to_owned()).collect())
    }

    pub fn preview(&self, _: gpui::Point<gpui::Pixels>, _: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|_| self.clone())
    }
}

impl Render for DraggedEntry {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy();
        let label = match self.location {
            _ if self.paths.len() > 1 => format!("{} items", self.paths.len()),
            Some((line, _)) => format!("{name}:{line}"),
            None => name.into_owned(),
        };
        crate::drag_preview(label, Some(if self.is_dir { crate::IconName::Folder } else { crate::IconName::File }), cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_carry_locations_without_granting_file_moves() {
        let file = Path::new("/project/file.rs");
        let drag = DraggedEntry::file(file).at(42, Some(7));
        assert!(!drag.can_move());
        assert_eq!(drag.location, Some((42, Some(7))));
        assert_eq!(drag.external_paths().paths(), &[file.to_owned()]);
    }

    #[test]
    fn tree_selection_keeps_its_order_without_repeating_the_source() {
        let paths = vec![PathBuf::from("/project/src"), PathBuf::from("/project/file.rs")];
        let drag = DraggedEntry::tree(paths[1].clone(), false, vec![(paths[0].clone(), true), (paths[1].clone(), false)]);
        assert!(drag.can_move());
        assert_eq!(drag.external_paths().paths(), paths.as_slice());
    }
}
