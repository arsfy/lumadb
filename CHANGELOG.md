## [0.0.2] - 2026-12-28

### Added

- **PostgreSQL schema navigation** — Browse, open, and create schemas (`New Schema…`, `Open Schema`) from the sidebar. Schema lists stay synced across sessions on the same database.
- **Sidebar drag-and-drop** — Reorder connections, groups, and tables via drag-and-drop, with automatic scrolling near list edges.
- **Persistent group state** — Sidebar group collapse/expand states are preserved across restarts.
- **Direct SQL assistant edits** — Added the `edit_query` tool so the SQL assistant updates the selection or current statement in place (or inserts at the cursor in an empty editor) without executing SQL.

### Fixed

- Refined sidebar drag-and-drop placement and hover expansion behavior for groups.
