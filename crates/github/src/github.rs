#[cfg(feature = "native")]
pub use api::delivery::*;
#[cfg(feature = "native")]
mod api;
#[cfg(feature = "native")]
mod copilot;
#[cfg(feature = "native")]
mod gh_cli;
mod models;
mod serde_helpers;
#[cfg(feature = "native")]
mod token_source;

#[cfg(feature = "native")]
pub use api::{
   GitHubAuthStatus, GitHubTokenIdentity, github_add_issue_comment, github_add_pr_comment,
   github_cancel_workflow_run, github_check_auth, github_checkout_pr, github_close_pull_request,
   github_create_issue, github_create_pull_request, github_delete_issue_comment,
   github_copilot_allowance, github_describe_token, github_dispatch_workflow, github_get_current_user,
   github_get_issue_details, github_get_pr_changes, github_get_pr_comments, github_get_pr_details, github_get_pr_diff,
   github_get_pr_files, github_get_workflow_job_logs, github_get_workflow_run_details,
   github_list_issue_types, github_list_issues, github_list_labels, github_list_milestones,
   github_list_notifications, github_list_prs, github_list_workflow_runs, github_list_workflows,
   github_lock_issue, github_merge_pull_request, github_rerun_workflow_run,
   github_resolve_notification_workflow_run, github_submit_pr_review, github_unlock_issue,
   github_update_issue, github_update_issue_comment, github_update_issue_state,
   github_pr_involves_user, github_update_pull_request,
};
#[cfg(feature = "native")]
pub use copilot::{CopilotAllowance, CopilotQuota};
#[cfg(feature = "native")]
pub use gh_cli::{gh_cli_token, is_gh_cli_installed};
pub use models::{
   GitHubNotification, IssueComment, IssueDetails, IssueListItem, IssueMilestone, IssueType, Label,
   LinkedIssue, PullRequest, PullRequestAuthor, PullRequestComment, PullRequestDetails,
   PullRequestFile, PullRequestReview, ReviewRequest, StatusCheck, WorkflowListItem,
   WorkflowRunDetails, WorkflowRunJob, WorkflowRunListItem, WorkflowRunStep,
};
#[cfg(feature = "native")]
pub use token_source::{
   GhCliAvailability, GitHubTokenSource, GitHubTokenStatus, ResolvedGitHubToken,
   TokenSourcePreference, TokenSources, cached_gh_cli_token, gh_cli_availability,
   github_token_status, invalidate_gh_cli_token_cache, non_blank, normalize_personal_access_token,
   resolve_token,
};

#[cfg(test)]
mod tests;
