# The Windows app is a Tauri shell over the brain WebSocket

Status: accepted

The Tauri process embeds the Rust client crates on one session thread and spawns only the Python brain. Driving the client executable instead would give no confirmations, voice or events. The WebSocket is opened from Rust because the brain refuses connections that carry a browser origin.
