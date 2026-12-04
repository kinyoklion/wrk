# Changelog

## [0.1.19](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.18...wrk-v0.1.19) (2026-12-04)

### Features

* **prs:** Enter opens the PR in the browser, s shows its session (#132) ([#132](https://github.com/kinyoklion/wrk/issues/132)) ([#131](https://github.com/kinyoklion/wrk/issues/131))
* offer to install new agent hooks on launch (#130) ([#130](https://github.com/kinyoklion/wrk/issues/130))
* **plugins:** let plugins confirm closing a listed tab (#129) ([#129](https://github.com/kinyoklion/wrk/issues/129))
* **prs:** track the pull requests sessions open (#126) ([#126](https://github.com/kinyoklion/wrk/issues/126))

## [0.1.18](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.17...wrk-v0.1.18) (2026-12-01)

### Features

* **sidebar:** resize the projects list (#124) ([#124](https://github.com/kinyoklion/wrk/issues/124)) ([#123](https://github.com/kinyoklion/wrk/issues/123))

## [0.1.17](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.16...wrk-v0.1.17) (2026-11-29)

### Features

* **plugins:** move files between wrk and a plugin's sessions (#122) ([#122](https://github.com/kinyoklion/wrk/issues/122))
* **plugins:** let a plugin end a listed session when its tab closes (#120) ([#120](https://github.com/kinyoklion/wrk/issues/120))
* **plugins:** let plugins remove the projects and sessions they list (#117) ([#117](https://github.com/kinyoklion/wrk/issues/117))
* **api:** let widgets and scripts create through a session plugin (#116) ([#116](https://github.com/kinyoklion/wrk/issues/116))
* **widgets:** widget plugins, notifications, and the wrk API (#110) (#114) ([#110](https://github.com/kinyoklion/wrk/issues/110)) ([#114](https://github.com/kinyoklion/wrk/issues/114))
* **ipc:** let panes ask the user to confirm and post status messages (#115) ([#115](https://github.com/kinyoklion/wrk/issues/115))
* **ui:** rounded corners on panes and dialogs (#109) (#113) ([#109](https://github.com/kinyoklion/wrk/issues/109)) ([#113](https://github.com/kinyoklion/wrk/issues/113))
* **plugins:** let plugins list their own projects and create them from a form (#107) ([#107](https://github.com/kinyoklion/wrk/issues/107))
* **review:** mouse support in the code-review overlay (#84) (#105) ([#84](https://github.com/kinyoklion/wrk/issues/84)) ([#105](https://github.com/kinyoklion/wrk/issues/105))
* **sidebar:** nest sessions under projects with session search (#103) (#104) ([#103](https://github.com/kinyoklion/wrk/issues/103)) ([#104](https://github.com/kinyoklion/wrk/issues/104))
* **plugins:** back projects with external session plugins (#102) ([#102](https://github.com/kinyoklion/wrk/issues/102))
* **sessions:** follow in-tab session switches and remember past session names (#87, #99, #100, #86) (#101) ([#87](https://github.com/kinyoklion/wrk/issues/87)) ([#99](https://github.com/kinyoklion/wrk/issues/99)) ([#100](https://github.com/kinyoklion/wrk/issues/100)) ([#86](https://github.com/kinyoklion/wrk/issues/86)) ([#101](https://github.com/kinyoklion/wrk/issues/101))
* **harness:** add Kimi coding-agent harness alongside Claude (#98) ([#98](https://github.com/kinyoklion/wrk/issues/98))
* **layout:** default new projects to tabbed layout (#92) ([#92](https://github.com/kinyoklion/wrk/issues/92))

### Bug Fixes

* **tabs:** restart a tab whose Claude session is gone, and show why agents exit (#121) ([#121](https://github.com/kinyoklion/wrk/issues/121))
* **review:** refuse review targets that start with '-' (#95) (#119) ([#95](https://github.com/kinyoklion/wrk/issues/95)) ([#119](https://github.com/kinyoklion/wrk/issues/119)) ([#96](https://github.com/kinyoklion/wrk/issues/96))
* **pane:** pass programs' clipboard copies on to the host terminal (#118) ([#118](https://github.com/kinyoklion/wrk/issues/118))
* **review:** expand tabs so tab-indented code keeps its layout (#106) (#111) ([#106](https://github.com/kinyoklion/wrk/issues/106)) ([#111](https://github.com/kinyoklion/wrk/issues/111))
* **sidebar:** mouse wheel scrolls the project list (#108) (#112) ([#108](https://github.com/kinyoklion/wrk/issues/108)) ([#112](https://github.com/kinyoklion/wrk/issues/112))
* **review:** resolve repo from invocation dir; real subcommands for `review` (#94, #95) (#96) ([#94](https://github.com/kinyoklion/wrk/issues/94)) ([#95](https://github.com/kinyoklion/wrk/issues/95)) ([#96](https://github.com/kinyoklion/wrk/issues/96)) ([#94](https://github.com/kinyoklion/wrk/issues/94)) ([#95](https://github.com/kinyoklion/wrk/issues/95))

## [0.1.16](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.15...wrk-v0.1.16) (2026-08-06)

### Features

* **review:** line comments, reporting, and review skills (#42) (#85) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#85](https://github.com/kinyoklion/wrk/issues/85)) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#81](https://github.com/kinyoklion/wrk/issues/81)) ([#83](https://github.com/kinyoklion/wrk/issues/83)) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#42](https://github.com/kinyoklion/wrk/issues/42))
* **review:** read-only side-by-side review overlay (#42) (#83) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#83](https://github.com/kinyoklion/wrk/issues/83)) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#81](https://github.com/kinyoklion/wrk/issues/81))
* **review:** diff engine for in-TUI code review (#42) (#81) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#81](https://github.com/kinyoklion/wrk/issues/81)) ([#42](https://github.com/kinyoklion/wrk/issues/42))

### Bug Fixes

* **ipc:** probe stale sockets by connecting, not by pid liveness (#91) ([#91](https://github.com/kinyoklion/wrk/issues/91))
* **deps:** raise ratatui floor to 0.30.2 for CellDiffOption (#88) (#90) ([#88](https://github.com/kinyoklion/wrk/issues/88)) ([#90](https://github.com/kinyoklion/wrk/issues/90))
* **review:** portable $WRK_BIN for hooks/skills + reap unclean-shutdown artifacts (#42) (#89) ([#42](https://github.com/kinyoklion/wrk/issues/42)) ([#89](https://github.com/kinyoklion/wrk/issues/89))
* **ui:** collapse the status line responsively on narrow windows (#27) (#80) ([#27](https://github.com/kinyoklion/wrk/issues/27)) ([#80](https://github.com/kinyoklion/wrk/issues/80))

## [0.1.15](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.14...wrk-v0.1.15) (2026-07-29)

### Features

* **status:** push hook status over the socket instead of polling files (#30) (#78) ([#30](https://github.com/kinyoklion/wrk/issues/30)) ([#78](https://github.com/kinyoklion/wrk/issues/78))

### Bug Fixes

* deterministic session IDs, named after the project (#62) (#76) ([#62](https://github.com/kinyoklion/wrk/issues/62)) ([#76](https://github.com/kinyoklion/wrk/issues/76)) ([#62](https://github.com/kinyoklion/wrk/issues/62)) ([#62](https://github.com/kinyoklion/wrk/issues/62))

## [0.1.14](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.13...wrk-v0.1.14) (2026-07-17)

### Features

* **markdown:** fullscreen zoom/pan image viewer (#74) ([#74](https://github.com/kinyoklion/wrk/issues/74))

## [0.1.13](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.12...wrk-v0.1.13) (2026-07-14)

### Features

* confirm before quitting the app (#73) ([#73](https://github.com/kinyoklion/wrk/issues/73)) ([#61](https://github.com/kinyoklion/wrk/issues/61))

### Bug Fixes

* expand `~` in project and markdown paths (#72) ([#72](https://github.com/kinyoklion/wrk/issues/72))
* **markdown:** fixed-size images with slice-on-scroll (#70) ([#70](https://github.com/kinyoklion/wrk/issues/70)) ([#69](https://github.com/kinyoklion/wrk/issues/69))

## [0.1.12](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.11...wrk-v0.1.12) (2026-07-10)

### Features

* **markdown:** render H1–H3 headings at true font size (#66) ([#66](https://github.com/kinyoklion/wrk/issues/66))

## [0.1.11](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.10...wrk-v0.1.11) (2026-07-10)

### Features

* **markdown:** transparent, auto-themed mermaid diagrams + background toggle (#65) ([#65](https://github.com/kinyoklion/wrk/issues/65))
* **markdown:** render mermaid diagrams via carcimaid (#64) ([#64](https://github.com/kinyoklion/wrk/issues/64))
* **markdown:** inline images incl. SVG in the viewer (#41) (#63) ([#41](https://github.com/kinyoklion/wrk/issues/41)) ([#63](https://github.com/kinyoklion/wrk/issues/63)) ([#41](https://github.com/kinyoklion/wrk/issues/41))
* **markdown:** alternating table row stripes + delineation (#56) (#60) ([#56](https://github.com/kinyoklion/wrk/issues/56)) ([#60](https://github.com/kinyoklion/wrk/issues/60))
* **markdown:** expose the markdown palette in settings (#57) (#59) ([#57](https://github.com/kinyoklion/wrk/issues/57)) ([#59](https://github.com/kinyoklion/wrk/issues/59)) ([#57](https://github.com/kinyoklion/wrk/issues/57))
* **markdown:** text selection + OSC 52 copy in the viewer (#49) (#58) ([#49](https://github.com/kinyoklion/wrk/issues/49)) ([#58](https://github.com/kinyoklion/wrk/issues/58)) ([#49](https://github.com/kinyoklion/wrk/issues/49))
* **markdown:** wrap table cells to the display width (#50) (#53) ([#50](https://github.com/kinyoklion/wrk/issues/50)) ([#53](https://github.com/kinyoklion/wrk/issues/53)) ([#50](https://github.com/kinyoklion/wrk/issues/50)) ([#50](https://github.com/kinyoklion/wrk/issues/50))

## [0.1.10](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.9...wrk-v0.1.10) (2026-07-07)

### Bug Fixes

* **release:** keep workspace member versions in lockstep with release bumps (#51) ([#51](https://github.com/kinyoklion/wrk/issues/51))

## [0.1.9](https://github.com/kinyoklion/wrk/compare/wrk-v0.1.8...wrk-v0.1.9) (2026-07-06)

### Features

* **ipc:** `wrk view` opens files in the running TUI + Claude skill (#41) (#48) ([#41](https://github.com/kinyoklion/wrk/issues/41)) ([#48](https://github.com/kinyoklion/wrk/issues/48)) ([#41](https://github.com/kinyoklion/wrk/issues/41))
* **tui:** markdown documents as tabs in the primary pane (#41) (#47) ([#41](https://github.com/kinyoklion/wrk/issues/41)) ([#47](https://github.com/kinyoklion/wrk/issues/47))
* **markdown:** workspace split + render library + standalone viewer (#41) (#45) ([#41](https://github.com/kinyoklion/wrk/issues/41)) ([#45](https://github.com/kinyoklion/wrk/issues/45)) ([#41](https://github.com/kinyoklion/wrk/issues/41)) ([#41](https://github.com/kinyoklion/wrk/issues/41))
* unload a project's session from the sidebar (#40) (#43) ([#40](https://github.com/kinyoklion/wrk/issues/40)) ([#43](https://github.com/kinyoklion/wrk/issues/43))

## 0.1.8 (2026-06-10)

### Features

* per-pane text selection + OSC 52 copy (#14) (#35) ([#14](https://github.com/kinyoklion/wrk/issues/14)) ([#35](https://github.com/kinyoklion/wrk/issues/35)) ([#14](https://github.com/kinyoklion/wrk/issues/14))
* bracketed paste support (#29) (#34) ([#29](https://github.com/kinyoklion/wrk/issues/29)) ([#34](https://github.com/kinyoklion/wrk/issues/34))
* open URLs by Shift+click or Alt+u picker (#32) (#33) ([#32](https://github.com/kinyoklion/wrk/issues/32)) ([#33](https://github.com/kinyoklion/wrk/issues/33))
* Customizable global shortcuts via [keys.global] in settings.toml (#28) ([#28](https://github.com/kinyoklion/wrk/issues/28)) ([#12](https://github.com/kinyoklion/wrk/issues/12))
* Per-project shell-pane passthrough toggled with F12 (#24) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#11](https://github.com/kinyoklion/wrk/issues/11))
* Add chrome theming via [theme] in settings.toml (#22) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#15](https://github.com/kinyoklion/wrk/issues/15))
* Forward Shift+Enter to claude as ESC+CR for multi-line input (#21) ([#21](https://github.com/kinyoklion/wrk/issues/21)) ([#16](https://github.com/kinyoklion/wrk/issues/16))
* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

### Bug Fixes

* deterministic claude session resumption (#36) ([#36](https://github.com/kinyoklion/wrk/issues/36))
* Forward Down click to mouse-aware panes regardless of focus (#25) ([#25](https://github.com/kinyoklion/wrk/issues/25)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#13](https://github.com/kinyoklion/wrk/issues/13))
* Build break on main from theme + passthrough merge collision (#26) ([#26](https://github.com/kinyoklion/wrk/issues/26)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24))
* Restore Alt+</> claude-tab shortcuts under kitty keyboard protocol (#23) ([#23](https://github.com/kinyoklion/wrk/issues/23)) ([#21](https://github.com/kinyoklion/wrk/issues/21))
* Route clicks on the Claude tab strip to switch tabs (#20) ([#20](https://github.com/kinyoklion/wrk/issues/20)) ([#17](https://github.com/kinyoklion/wrk/issues/17)) ([#9](https://github.com/kinyoklion/wrk/issues/9))
* Mark wide-char spacer cells as skip and capture combining marks (#18) ([#18](https://github.com/kinyoklion/wrk/issues/18))

## 0.1.7 (2026-06-10)

### Features

* per-pane text selection + OSC 52 copy (#14) (#35) ([#14](https://github.com/kinyoklion/wrk/issues/14)) ([#35](https://github.com/kinyoklion/wrk/issues/35)) ([#14](https://github.com/kinyoklion/wrk/issues/14))
* bracketed paste support (#29) (#34) ([#29](https://github.com/kinyoklion/wrk/issues/29)) ([#34](https://github.com/kinyoklion/wrk/issues/34))
* open URLs by Shift+click or Alt+u picker (#32) (#33) ([#32](https://github.com/kinyoklion/wrk/issues/32)) ([#33](https://github.com/kinyoklion/wrk/issues/33))
* Customizable global shortcuts via [keys.global] in settings.toml (#28) ([#28](https://github.com/kinyoklion/wrk/issues/28)) ([#12](https://github.com/kinyoklion/wrk/issues/12))
* Per-project shell-pane passthrough toggled with F12 (#24) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#11](https://github.com/kinyoklion/wrk/issues/11))
* Add chrome theming via [theme] in settings.toml (#22) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#15](https://github.com/kinyoklion/wrk/issues/15))
* Forward Shift+Enter to claude as ESC+CR for multi-line input (#21) ([#21](https://github.com/kinyoklion/wrk/issues/21)) ([#16](https://github.com/kinyoklion/wrk/issues/16))
* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

### Bug Fixes

* deterministic claude session resumption (#36) ([#36](https://github.com/kinyoklion/wrk/issues/36))
* Forward Down click to mouse-aware panes regardless of focus (#25) ([#25](https://github.com/kinyoklion/wrk/issues/25)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#13](https://github.com/kinyoklion/wrk/issues/13))
* Build break on main from theme + passthrough merge collision (#26) ([#26](https://github.com/kinyoklion/wrk/issues/26)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24))
* Restore Alt+</> claude-tab shortcuts under kitty keyboard protocol (#23) ([#23](https://github.com/kinyoklion/wrk/issues/23)) ([#21](https://github.com/kinyoklion/wrk/issues/21))
* Route clicks on the Claude tab strip to switch tabs (#20) ([#20](https://github.com/kinyoklion/wrk/issues/20)) ([#17](https://github.com/kinyoklion/wrk/issues/17)) ([#9](https://github.com/kinyoklion/wrk/issues/9))
* Mark wide-char spacer cells as skip and capture combining marks (#18) ([#18](https://github.com/kinyoklion/wrk/issues/18))

## 0.1.6 (2026-05-13)

### Features

* per-pane text selection + OSC 52 copy (#14) (#35) ([#14](https://github.com/kinyoklion/wrk/issues/14)) ([#35](https://github.com/kinyoklion/wrk/issues/35)) ([#14](https://github.com/kinyoklion/wrk/issues/14))
* bracketed paste support (#29) (#34) ([#29](https://github.com/kinyoklion/wrk/issues/29)) ([#34](https://github.com/kinyoklion/wrk/issues/34))
* open URLs by Shift+click or Alt+u picker (#32) (#33) ([#32](https://github.com/kinyoklion/wrk/issues/32)) ([#33](https://github.com/kinyoklion/wrk/issues/33))
* Customizable global shortcuts via [keys.global] in settings.toml (#28) ([#28](https://github.com/kinyoklion/wrk/issues/28)) ([#12](https://github.com/kinyoklion/wrk/issues/12))
* Per-project shell-pane passthrough toggled with F12 (#24) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#11](https://github.com/kinyoklion/wrk/issues/11))
* Add chrome theming via [theme] in settings.toml (#22) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#15](https://github.com/kinyoklion/wrk/issues/15))
* Forward Shift+Enter to claude as ESC+CR for multi-line input (#21) ([#21](https://github.com/kinyoklion/wrk/issues/21)) ([#16](https://github.com/kinyoklion/wrk/issues/16))
* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

### Bug Fixes

* Forward Down click to mouse-aware panes regardless of focus (#25) ([#25](https://github.com/kinyoklion/wrk/issues/25)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#13](https://github.com/kinyoklion/wrk/issues/13))
* Build break on main from theme + passthrough merge collision (#26) ([#26](https://github.com/kinyoklion/wrk/issues/26)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24))
* Restore Alt+</> claude-tab shortcuts under kitty keyboard protocol (#23) ([#23](https://github.com/kinyoklion/wrk/issues/23)) ([#21](https://github.com/kinyoklion/wrk/issues/21))
* Route clicks on the Claude tab strip to switch tabs (#20) ([#20](https://github.com/kinyoklion/wrk/issues/20)) ([#17](https://github.com/kinyoklion/wrk/issues/17)) ([#9](https://github.com/kinyoklion/wrk/issues/9))
* Mark wide-char spacer cells as skip and capture combining marks (#18) ([#18](https://github.com/kinyoklion/wrk/issues/18))

## 0.1.5 (2026-05-12)

### Features

* bracketed paste support (#29) (#34) ([#29](https://github.com/kinyoklion/wrk/issues/29)) ([#34](https://github.com/kinyoklion/wrk/issues/34))
* open URLs by Shift+click or Alt+u picker (#32) (#33) ([#32](https://github.com/kinyoklion/wrk/issues/32)) ([#33](https://github.com/kinyoklion/wrk/issues/33))
* Customizable global shortcuts via [keys.global] in settings.toml (#28) ([#28](https://github.com/kinyoklion/wrk/issues/28)) ([#12](https://github.com/kinyoklion/wrk/issues/12))
* Per-project shell-pane passthrough toggled with F12 (#24) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#11](https://github.com/kinyoklion/wrk/issues/11))
* Add chrome theming via [theme] in settings.toml (#22) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#15](https://github.com/kinyoklion/wrk/issues/15))
* Forward Shift+Enter to claude as ESC+CR for multi-line input (#21) ([#21](https://github.com/kinyoklion/wrk/issues/21)) ([#16](https://github.com/kinyoklion/wrk/issues/16))
* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

### Bug Fixes

* Forward Down click to mouse-aware panes regardless of focus (#25) ([#25](https://github.com/kinyoklion/wrk/issues/25)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#13](https://github.com/kinyoklion/wrk/issues/13))
* Build break on main from theme + passthrough merge collision (#26) ([#26](https://github.com/kinyoklion/wrk/issues/26)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24))
* Restore Alt+</> claude-tab shortcuts under kitty keyboard protocol (#23) ([#23](https://github.com/kinyoklion/wrk/issues/23)) ([#21](https://github.com/kinyoklion/wrk/issues/21))
* Route clicks on the Claude tab strip to switch tabs (#20) ([#20](https://github.com/kinyoklion/wrk/issues/20)) ([#17](https://github.com/kinyoklion/wrk/issues/17)) ([#9](https://github.com/kinyoklion/wrk/issues/9))
* Mark wide-char spacer cells as skip and capture combining marks (#18) ([#18](https://github.com/kinyoklion/wrk/issues/18))

## 0.1.4 (2026-05-07)

### Features

* Per-project shell-pane passthrough toggled with F12 (#24) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#11](https://github.com/kinyoklion/wrk/issues/11))
* Add chrome theming via [theme] in settings.toml (#22) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#15](https://github.com/kinyoklion/wrk/issues/15))
* Forward Shift+Enter to claude as ESC+CR for multi-line input (#21) ([#21](https://github.com/kinyoklion/wrk/issues/21)) ([#16](https://github.com/kinyoklion/wrk/issues/16))
* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

### Bug Fixes

* Forward Down click to mouse-aware panes regardless of focus (#25) ([#25](https://github.com/kinyoklion/wrk/issues/25)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24)) ([#13](https://github.com/kinyoklion/wrk/issues/13)) ([#13](https://github.com/kinyoklion/wrk/issues/13))
* Build break on main from theme + passthrough merge collision (#26) ([#26](https://github.com/kinyoklion/wrk/issues/26)) ([#22](https://github.com/kinyoklion/wrk/issues/22)) ([#24](https://github.com/kinyoklion/wrk/issues/24))
* Restore Alt+</> claude-tab shortcuts under kitty keyboard protocol (#23) ([#23](https://github.com/kinyoklion/wrk/issues/23)) ([#21](https://github.com/kinyoklion/wrk/issues/21))
* Route clicks on the Claude tab strip to switch tabs (#20) ([#20](https://github.com/kinyoklion/wrk/issues/20)) ([#17](https://github.com/kinyoklion/wrk/issues/17)) ([#9](https://github.com/kinyoklion/wrk/issues/9))
* Mark wide-char spacer cells as skip and capture combining marks (#18) ([#18](https://github.com/kinyoklion/wrk/issues/18))

## 0.1.3 (2026-05-06)

### Features

* Forward mouse events to PTY apps that enable mouse reporting (#9) ([#9](https://github.com/kinyoklion/wrk/issues/9)) ([#4](https://github.com/kinyoklion/wrk/issues/4))
* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

## 0.1.2 (2026-05-06)

### Features

* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))

## 0.1.1 (2026-05-06)

### Features

* Multiple Claude sessions per project and per-directory projects (#3) ([#3](https://github.com/kinyoklion/wrk/issues/3)) ([#1](https://github.com/kinyoklion/wrk/issues/1))
