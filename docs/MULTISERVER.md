# Server management and recovery

The server library separates **All**, **On this computer**, **Saved addresses**, and **Shared worlds / Multi**.

Local dedicated servers can run independently of a client instance; binding one enables **Start and play**. External entries keep an address and an optional client instance. Compatible Minecraft versions use Quick Play; older versions receive a saved server entry.

MultiServer maintains a shared world revision and host claims. World synchronization remains separate from executable mods: server-compatible mods are prepared from the already installed local instance.

## Changes in Beta 20

- Limit incoming MultiServer work to four concurrent connections.
- Retry transient file-transfer failures up to three times.
- Observe download cancellation while receiving files.
- Verify replacements before applying them.
- Move previous changed/removed files into a sync-recovery transaction folder beside the server and roll back touched files if applying a revision fails. This moves the affected files and does not copy an entire world.
- Prepare and verify a replacement server mod directory before swapping it in.
- Write revision records and the current manifest atomically.
- Clear stale readiness/player state when the managed process has exited.

Recovery folders intentionally retain previous files. The journal.json file lists affected relative paths; a complete marker means that file application finished. A failed operation preserves its recovery location in the error. Stop the server before inspecting or restoring backups.

A machine shutdown during the sequence of multiple file renames can still require manual recovery. A group of filesystem operations is not a single crash-atomic transaction. Host claims and revision checks do not replace regular world backups.
