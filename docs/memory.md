# Memory in Athas

Open **AI → Memory** from the command palette. Choose **Project** for a decision that
belongs to the current workspace or **Personal** for a preference you want across projects.
Save a title and a Markdown note. A new memory starts private.

## Choose what reaches an agent

- **Use in session** attaches a copy to the most recently active session in the current
  project. Review or remove the attachment before sending. Project notes require a session
  with the same working directory.
- **Edit → Private** lets you choose individual agents. Save to include the note with
  ordinary messages to those agents. Slash commands skip automatic memories.
- **Pause auto-include** suspends automatic sharing for the selected scope. Return a note
  to **Private** to clear its agent list. Duplicating a note starts a private copy.

Athas includes project notes first, then personal notes. Within each scope pinned notes
come first, then recently updated notes. If a note would exceed the combined 12 KiB
budget, Athas skips the whole note and reports how many were skipped.

The desktop app stores notes as plain JSON under `libraries` in its local data directory.
The absolute project path identifies the project library. Moving a checkout or opening
another worktree gives it a separate library. Notes stay outside the repository.
Keep credentials out of notes. Once sent, a copy can remain in conversation history and
with the agent provider even after you edit or delete the original.

## Organize memories and skills

Use **New folder** and enter a path such as `Frontend/Accessibility` to create both levels.
Drag an item or folder onto another folder, or drag it below the list to return it to
the root. You can also use **Move to folder** on an item or edit a folder's full path.
Grouping a skill leaves its installation path and slash command intact.

Click a paragraph to edit it in place. Type `/` to insert a block. Select text for
formatting, or use the handle beside a block to move it or change its type.
Enter continues a list and exits an empty item. Tab and Shift+Tab change indentation
across selected list items. Click a task to check it off. Use Cmd+S or Ctrl+S to
save a memory or saved skill, including the block you are still typing in.
