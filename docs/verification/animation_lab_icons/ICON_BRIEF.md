# Animation Lab — Timeline icon review

Original vector artwork prepared for this project; no external icon set or assets used. All SVGs have a transparent background, explicit white strokes/fills, and a 24×24 viewBox. State colors are supplied by the UI (egui tint / selected frame). Loop is included; track filters stay text. Asset path: `tools/animation_lab/assets/icons/`.

**Status (editor `0.4.2`):** Assets and toolbar integration landed. SVGs load through `tools/animation_lab/src/icons.rs` (`resvg` → egui textures). Optional live Lab visual smoke after merge to `DEV`.

| Filename | Tooltip | Notes |
|---|---|---|
| `play.svg` | Toggle playback (Space) | Play triangle |
| `pause.svg` | Toggle playback (Space) | Pause bars |
| `prev_key.svg` | Jump to previous visible key (,) | Previous keyframe |
| `next_key.svg` | Jump to next visible key (.) | Next keyframe |
| `loop.svg` | Loop | Optional loop toggle |
| `auto_key_on.svg` | Auto Key On… | Solid recording dot |
| `auto_key_off.svg` | Auto Key Off… | Slashed recording dot |
| `set_key.svg` | Commit pending / add selected channel (K) | Single keyframe diamond |
| `set_bone_keys.svg` | Key all authorable channels on selected bone | Bone + keyframe |
| `discard_pose.svg` | Drop uncommitted pose (Esc) | Discard cross |
| `add_key.svg` | Insert selected channel at playhead | Keyframe + plus |
| `delete_keys.svg` | Delete selected keys (Delete) | Keyframe + cross |
| `duplicate_keys.svg` | Duplicate at playhead (Ctrl+D) | Two keyframes + plus |
| `copy_keys.svg` | Copy selected keyframes (Ctrl+C) | Overlapping keyframes |
| `paste_keys.svg` | Paste keys (Ctrl+V) | Clipboard + keyframe |
| `copy_pose.svg` | Copy full pose (Ctrl+Shift+C) | Figure + copy sheets |
| `copy_bone_pose.svg` | Copy selected bone pose (Ctrl+Shift+B) | Bone + copy sheets |
| `paste_pose.svg` | Paste pose (Ctrl+Shift+V) | Clipboard + figure |
| `paste_reversed.svg` | Paste reversed (D − t) | Opposite time arrows |
| `pose_to_start.svg` | Write pose into keys at t=0 | Figure + jump to start |
| `select_at_playhead.svg` | Select all keys at playhead | Keyframe on playhead with selection ticks |
| `select_all_visible.svg` | Select all visible (Ctrl+A) | Multiple keyframes enclosed |
| `delete_at_playhead.svg` | Delete all keys at playhead | Playhead keyframe + cross |
| `frame_all.svg` | Fit view to all keys | Fit all / center cross |
| `frame_selected.svg` | Fit view to selected keys | Fit selected keyframe |
