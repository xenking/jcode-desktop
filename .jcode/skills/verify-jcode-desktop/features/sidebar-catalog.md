# Sidebar catalog

Run the offline fixture on macOS from the repository root.

```sh
RUN=target/verify-sidebar-catalog
python3 scripts/verify-jcode-desktop.py launch --fixture sidebar-catalog --window-width 1100 --run "$RUN"
python3 scripts/verify-jcode-desktop.py doctor --run "$RUN"
python3 scripts/verify-jcode-desktop.py screenshot --run "$RUN" --name by-project.png
python3 scripts/verify-jcode-desktop.py drive --run "$RUN" --action click --params '{"selector":"sidebar-grouping"}'
python3 scripts/verify-jcode-desktop.py screenshot --run "$RUN" --name one-list.png
python3 scripts/verify-jcode-desktop.py cleanup --run "$RUN"
```

Inspect the same four buttons across both layouts. The first frame should show
project headings. The second should retain connection headings and workspace
numbers but omit project headings. In both, look for the owner question above
the connection groups. The parser row should show a warm prompt-cache timer;
the migration row should show the expired timer. These are offline timing
facts from fixture response events, not live calls to a provider.
