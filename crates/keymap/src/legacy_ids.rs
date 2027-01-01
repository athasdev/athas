//! Ids the command palette used before its entries became registered commands
//! (`legacy-palette-ids.ts`). Recent commands and saved keybindings may still hold them.

const LEGACY_PALETTE_IDS: &[(&str, &str)] = &[
    ("markdown-preview", "markdown.togglePreview"),
    ("toggle-sidebar", "workbench.toggleSidebar"),
    ("toggle-bottom-pane", "workbench.toggleBottomPane"),
    ("toggle-terminal", "view.toggleTerminal"),
    ("toggle-diagnostics-panel", "workbench.toggleDiagnostics"),
    ("toggle-find-view", "workbench.showFind"),
    ("toggle-native-menu-bar", "view.toggleNativeMenuBar"),
    ("toggle-compact-menu-bar", "view.toggleCompactMenuBar"),
    ("view-zoom-in", "workbench.zoomIn"),
    ("view-zoom-out", "workbench.zoomOut"),
    ("view-reset-zoom", "workbench.zoomReset"),
    ("browser-new-tab", "browser.newTab"),
    ("browser-open-url", "browser.openUrl"),
    ("terminal-new", "terminal.new"),
    ("terminal-generate-name", "terminal.generateName"),
    ("terminal-find", "terminal.find"),
    ("terminal-previous-command", "terminal.previousCommand"),
    ("terminal-next-command", "terminal.nextCommand"),
    ("terminal-clear", "terminal.clear"),
    ("terminal-select-all", "terminal.selectAll"),
    ("terminal-copy-last-command-output", "terminal.copyLastCommandOutput"),
    ("terminal-split-right", "terminal.split"),
    ("terminal-split-down", "terminal.splitDown"),
    ("terminal-unsplit", "terminal.unsplit"),
    ("terminal-focus-next-pane", "terminal.focusNextPane"),
    ("terminal-focus-previous-pane", "terminal.focusPreviousPane"),
    ("terminal-zoom-in", "terminal.zoomIn"),
    ("terminal-zoom-out", "terminal.zoomOut"),
    ("terminal-reset-zoom", "terminal.resetZoom"),
    ("open-settings", "workbench.openSettings"),
    ("send-product-feedback", "help.sendProductFeedback"),
    ("show-whats-new", "help.showWhatsNew"),
    ("open-onboarding", "help.openOnboarding"),
    ("open-settings-json", "preferences.openSettingsJson"),
    ("color-theme", "preferences.colorTheme"),
    ("toggle-vim-mode", "settings.toggleVimMode"),
    ("toggle-word-wrap", "editor.toggleWordWrap"),
    ("toggle-line-numbers", "editor.toggleLineNumbers"),
    ("toggle-relative-line-numbers", "settings.toggleRelativeLineNumbers"),
    ("toggle-auto-save", "settings.toggleAutoSave"),
    ("toggle-auto-detect-language", "settings.toggleAutoDetectLanguage"),
    ("toggle-format-on-save", "settings.toggleFormatOnSave"),
    ("toggle-auto-completion", "settings.toggleAutoCompletion"),
    ("toggle-parameter-hints", "settings.toggleParameterHints"),
    ("toggle-inlay-hints", "settings.toggleInlayHints"),
    ("toggle-code-lens", "settings.toggleCodeLens"),
    ("toggle-semantic-tokens", "settings.toggleSemanticTokens"),
    ("toggle-ai-completion", "settings.toggleAiCompletion"),
    ("toggle-show-minimap", "workbench.toggleMinimap"),
    ("toggle-telemetry", "settings.toggleTelemetry"),
    ("toggle-breadcrumbs", "features.toggleBreadcrumbs"),
    ("toggle-diagnostics", "features.toggleDiagnostics"),
    ("toggle-debugger-feature", "features.toggleDebugger"),
    ("toggle-search-feature", "features.toggleSearch"),
    ("toggle-git-feature", "features.toggleGit"),
    ("toggle-terminal-feature", "features.toggleTerminal"),
    ("toggle-ai-chat-feature", "features.toggleAgentSessions"),
    ("toggle-remote-feature", "features.toggleRemote"),
    ("toggle-commands-persistence", "features.togglePersistentCommands"),
    ("view-show-files", "view.showFiles"),
    ("view-show-git", "view.showGit"),
    ("view-show-github-prs", "view.showPullRequests"),
    ("view-show-debugger", "view.showRunAndDebug"),
    ("view-show-outline", "view.showOutline"),
    ("search-global", "workbench.showGlobalSearch"),
    ("view-show-extensions", "view.showIntegrations"),
    ("quick-open", "file.quickOpen"),
    ("go-to-symbol-in-editor", "go.symbolInEditor"),
    ("pane-toggle-fullscreen", "workbench.toggleActivePaneFullscreen"),
    ("pane-split-editor-right", "workbench.splitEditorRight"),
    ("pane-split-editor-down", "workbench.splitEditorDown"),
    ("pane-close-editor-group", "workbench.closeEditorGroup"),
    ("pane-close-other-editor-groups", "workbench.closeOtherEditorGroups"),
    ("pane-move-editor-next-group", "workbench.moveEditorToNextGroup"),
    ("pane-move-editor-previous-group", "workbench.moveEditorToPreviousGroup"),
    ("pane-reset-editor-group-sizes", "workbench.resetEditorGroupSizes"),
    ("pane-toggle-editor-group-lock", "workbench.toggleEditorGroupLock"),
    ("team-workspace", "workspace.manage"),
    ("share-buffer", "share.buffer"),
    ("share-selection", "share.selection"),
    ("share-agent", "share.agent"),
    ("file-new", "file.new"),
    ("file-new-document", "file.newDocument"),
    ("file-open-project", "file.open"),
    ("file-save", "file.save"),
    ("file-save-all", "file.saveAll"),
    ("file-save-as", "file.saveAs"),
    ("file-local-history", "file.localHistory"),
    ("tab-close", "file.close"),
    ("tab-next", "workbench.nextTab"),
    ("tab-previous", "workbench.previousTab"),
    ("tab-reopen", "file.reopenClosed"),
    ("window-new-terminal", "window.newTerminalWindow"),
    ("window-new-settings", "workbench.openSettings"),
    ("window.newSettingsWindow", "workbench.openSettings"),
    ("window-new-extensions", "window.newExtensionsWindow"),
    ("window-minimize", "window.minimize"),
    ("window-maximize", "window.toggleMaximize"),
    ("window-fullscreen", "window.toggleFullscreen"),
    ("git-branch-manager", "git.openBranchManager"),
    ("git-checkout-branch", "git.checkoutBranch"),
    ("git-worktree-manager", "git.manageWorktrees"),
    ("git-create-branch", "git.createBranch"),
    ("git-delete-branch", "git.deleteBranch"),
    ("git-show-branch-diff", "git.showBranchDiff"),
    ("git-select-repository", "git.selectRepository"),
    ("git-initialize-repository", "git.initializeRepository"),
    ("git-show-changes", "git.showChanges"),
    ("git-show-history", "git.showHistory"),
    ("git-manage-remotes", "git.manageRemotes"),
    ("git-add-remote", "git.addRemote"),
    ("git-remove-remote", "git.removeRemote"),
    ("git-manage-tags", "git.manageTags"),
    ("git-create-tag", "git.createTag"),
    ("git-delete-tag", "git.deleteTag"),
    ("git-compare-tags", "git.compareTags"),
    ("git-view-stashes", "git.viewStashes"),
    ("git-apply-stash", "git.applyStash"),
    ("git-pop-stash", "git.popStash"),
    ("git-drop-stash", "git.dropStash"),
    ("git-stage-all", "git.stageAll"),
    ("git-unstage-all", "git.unstageAll"),
    ("git-commit", "git.commit"),
    ("git-push", "git.push"),
    ("git-pull", "git.pull"),
    ("git-fetch", "git.fetch"),
    ("git-discard-all", "git.discardAll"),
    ("git-refresh", "git.refresh"),
    ("github-show-releases", "github.showReleases"),
    ("github-show-deployments", "github.showDeployments"),
    ("github-new-release", "github.newRelease"),
    ("github-new-issue", "github.newIssue"),
    ("github-new-pull-request", "github.newPullRequest"),
    ("github-run-workflow", "github.runWorkflow"),
    ("github-show-pull-requests", "github.showPullRequests"),
    ("github-show-issues", "github.showIssues"),
    ("github-show-actions", "github.showActions"),
    ("github-refresh", "github.refresh"),
    ("github-check-auth", "github.checkAuthentication"),
    ("github-connect-account", "github.connectAccount"),
    ("ai-open-agent-window", "ai.openAgentInNewWindow"),
    ("ai-cycle-agent-mode", "ai.cycleAgentMode"),
    ("ai-review-agent-changes", "ai.reviewPendingAgentChanges"),
    ("ai-keep-all-agent-changes", "ai.keepAllAgentChanges"),
    ("ai-reject-all-agent-changes", "ai.rejectAllAgentChanges"),
    ("ai-keep-agent-change", "ai.keepAgentHunk"),
    ("ai-undo-agent-change", "ai.rejectAgentHunk"),
    ("ai-new-agent", "workbench.agentLauncher"),
    ("ai-add-selection-to-chat", "editor.addSelectionToChat"),
    ("ai-add-selection-to-new-chat", "editor.addSelectionToNewChat"),
    ("ai-manage-allowed-commands", "ai.manageAllowedCommands"),
    ("ai-open-acp-inspector", "ai.openAcpInspector"),
    ("ai-open-agent-cli-in-terminal", "ai.openAgentCliInTerminal"),
    ("ai-log-out-agent", "ai.logOutOfAgent"),
    ("lsp-status", "lsp.showStatus"),
    ("developer-open-athas-log", "developer.openAthasLog"),
    ("cli-install", "cli.installTerminalCommand"),
    ("vim-normal-mode", "vim.enterNormalMode"),
    ("vim-insert-mode", "vim.enterInsertMode"),
    ("vim-visual-mode", "vim.enterVisualMode"),
];

const LEGACY_SETTINGS_TAB_PREFIX: &str = "open-settings-tab-";

/// The command id an old palette id became, or `id` itself (`migrateLegacyPaletteId`).
pub fn migrate_legacy_command_id(id: &str) -> String {
    if let Some(tab) = id.strip_prefix(LEGACY_SETTINGS_TAB_PREFIX) {
        return format!("preferences.openSettingsTab.{tab}");
    }
    LEGACY_PALETTE_IDS.iter().find(|(legacy, _)| *legacy == id).map_or_else(|| id.to_string(), |(_, current)| current.to_string())
}

/// Every old id with the command it became.
pub fn legacy_command_ids() -> &'static [(&'static str, &'static str)] {
    LEGACY_PALETTE_IDS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_ids_become_commands() {
        assert_eq!(migrate_legacy_command_id("git-push"), "git.push");
        assert_eq!(migrate_legacy_command_id("open-settings-tab-keyboard"), "preferences.openSettingsTab.keyboard");
        assert_eq!(migrate_legacy_command_id("extension-command:demo.run"), "extension-command:demo.run");
        for &(legacy, command) in legacy_command_ids() {
            assert_eq!(migrate_legacy_command_id(legacy), command, "{legacy}");
        }
    }

    #[test]
    fn no_old_id_shadows_a_command() {
        let shadowing: Vec<&str> = legacy_command_ids().iter().map(|(legacy, _)| *legacy).filter(|id| crate::command(id).is_some()).collect();
        assert!(shadowing.is_empty(), "{shadowing:?}");
    }
}
