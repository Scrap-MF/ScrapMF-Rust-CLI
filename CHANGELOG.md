# Changelog

## Unreleased

- Schedule independent multi-site downloads from tasks, profiles and custom
  sources with Watch, a user systemd service, CLI and interactive controls.
- Store new task downloads by task, site, account and content type. Existing
  downloads stay in place.
- Keep separate histories when a monitor name is reused. Earlier records
  remain available with `watch history --archived`. Automatic retention is
  opt-in. A stalled desktop notification no longer blocks other monitors.
- Respect account-specific cookie choices in saved profiles and site defaults
  for direct URLs. Keep optional keyring misses out of normal terminal output.
- Keep the interactive screen open between menus and redraw static views
  only on input or resize. Respect cancellation before opening the editor.
- Share session locks, cooldowns and explicit restriction recovery across
  processes. Persist server retry deadlines independently of Archive.
- Require guarded Threads 1.6.0 and TikTok 1.7.2 plugins. Stop managed
  gallery-dl requests on restricted HTTP responses.
- Group downloads in the interactive dashboard by task/profile, site, account
  and content. Full "All" selections for Threads and TikTok run in one native
  plugin process without content-selection flags; files then follow the
  plugin's native layout instead of separate content folders. Partial
  selections keep their content-specific flags and folders.
