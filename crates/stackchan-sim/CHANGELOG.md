# Changelog

## [0.27.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.27.2...stackchan-sim-v0.27.3) (2027-01-01)


### Bug Fixes

* **net:** load a settings file that has an empty Wi-Fi name ([#742](https://github.com/andymai/stackchan-kai/issues/742)) ([9f3e84a](https://github.com/andymai/stackchan-kai/commit/9f3e84af7413e79773bb170ba77915529f5c5fec))

## [0.27.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.27.1...stackchan-sim-v0.27.2) (2026-12-28)

## [0.27.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.27.0...stackchan-sim-v0.27.1) (2026-12-28)


### Bug Fixes

* **firmware:** sync the clock each hour, and make sleep mode limp and silent ([#703](https://github.com/andymai/stackchan-kai/issues/703)) ([f574b75](https://github.com/andymai/stackchan-kai/commit/f574b75891e215cbee23cf2b9f4891ce0f36dfac))

## [0.27.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.26.0...stackchan-sim-v0.27.0) (2026-12-28)


### ⚠ BREAKING CHANGES

* **ota:** Flash each robot one time over USB before the next update over the network. A robot with older firmware refuses a new image with status 400. Export the new STACKCHAN_OTA_PUBLIC_KEY that `just ota pubkey <key>` prints, and then run `just fmr`.

### Features

* **core:** decorator overlay layer + 3 trigger modifiers ([#223](https://github.com/andymai/stackchan-kai/issues/223)) ([057e56e](https://github.com/andymai/stackchan-kai/commit/057e56e5d3ae8b585858fdd0b963a836ae72232b))
* **core:** expand emotion palette with 7 new variants ([#216](https://github.com/andymai/stackchan-kai/issues/216)) ([21f6b20](https://github.com/andymai/stackchan-kai/commit/21f6b20dd497f82f8f9efbda134b87869e5f69f4))
* **core:** face-level Thinking state across the sidecar round-trip ([#394](https://github.com/andymai/stackchan-kai/issues/394)) ([4a3fdfd](https://github.com/andymai/stackchan-kai/commit/4a3fdfddab93f4b3af024725b314072fdff4e577))
* **core:** HeadFromBodyGesture — randomized head nudge on swipe / press ([#285](https://github.com/andymai/stackchan-kai/issues/285)) ([1b8f5da](https://github.com/andymai/stackchan-kai/commit/1b8f5daf9c570ad25a8211997c7ca4e5edb2fbb6))
* **core:** mood presets + closed-eye smile on Petted ([#219](https://github.com/andymai/stackchan-kai/issues/219)) ([03c4a51](https://github.com/andymai/stackchan-kai/commit/03c4a51583f7f029de272014dad69faf81a0a984))
* **core:** rounded-square eyes, smile-arc closed eye, gradient cheeks ([#357](https://github.com/andymai/stackchan-kai/issues/357)) ([89d8f8a](https://github.com/andymai/stackchan-kai/commit/89d8f8a3cb5d5f93cc0d50d22ebce89c2f8837c2))
* **core:** speech-bubble overlay primitive ([#240](https://github.com/andymai/stackchan-kai/issues/240)) ([fe98f66](https://github.com/andymai/stackchan-kai/commit/fe98f66d8e8185b55a0e8e7e6adf9763cd519c23))
* dance choreography — POST /dance keyframe stream + DancePlayer modifier ([#288](https://github.com/andymai/stackchan-kai/issues/288)) ([2695ed0](https://github.com/andymai/stackchan-kai/commit/2695ed06de7679d856f3685fc76d184958501951))
* face geometry presets — POST /face-geometry + selectable silhouettes ([#290](https://github.com/andymai/stackchan-kai/issues/290)) ([cbe2d4f](https://github.com/andymai/stackchan-kai/commit/cbe2d4f1f354ae0d534e1718f5cc0272b1fa1ef0))
* **ota:** sign firmware updates with SLH-DSA as well as Ed25519 ([#701](https://github.com/andymai/stackchan-kai/issues/701)) ([de8652f](https://github.com/andymai/stackchan-kai/commit/de8652f9d0ff90bbbca5ae872b3376448df8fa6f))
* **sim:** offline STACKCHAN.RON appearance CLI ([#569](https://github.com/andymai/stackchan-kai/issues/569)) ([9792aa3](https://github.com/andymai/stackchan-kai/commit/9792aa312daeb75dca97ec5b547e5ad415340c45))
* **sim:** sc-ota signer and just recipes for POST /firmware/update ([#660](https://github.com/andymai/stackchan-kai/issues/660)) ([5475e62](https://github.com/andymai/stackchan-kai/commit/5475e62503ad0e9c20eb81727c0ce88dbc3d5bfd))


### Bug Fixes

* **core:** use slice fill for LED ring frame ([#629](https://github.com/andymai/stackchan-kai/issues/629)) ([abbac3f](https://github.com/andymai/stackchan-kai/commit/abbac3f0987b9d580bb599544187a4500a7c2436))
* **deps:** move the workspace crates to heapless 0.9.4 ([#681](https://github.com/andymai/stackchan-kai/issues/681)) ([438f6aa](https://github.com/andymai/stackchan-kai/commit/438f6aa0072d6493171c3aba8e68cc194d1d3d21))
* restore the sc-ota bin gate and keep bindgen off host include dirs ([#668](https://github.com/andymai/stackchan-kai/issues/668)) ([28221b6](https://github.com/andymai/stackchan-kai/commit/28221b6712f7d02f19fa30ccec22eb8fb5fd6307))
* **sim:** show the --ssid flag of sc-config and refuse an empty value ([#706](https://github.com/andymai/stackchan-kai/issues/706)) ([eadf8ce](https://github.com/andymai/stackchan-kai/commit/eadf8cecb46d4074337f7090703992b996536113))

## [0.26.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.25.0...stackchan-sim-v0.26.0) (2026-12-28)


### ⚠ BREAKING CHANGES

* **ota:** Flash each robot one time over USB before the next update over the network. A robot with older firmware refuses a new image with status 400. Export the new STACKCHAN_OTA_PUBLIC_KEY that `just ota pubkey <key>` prints, and then run `just fmr`.

### Features

* **core:** decorator overlay layer + 3 trigger modifiers ([#223](https://github.com/andymai/stackchan-kai/issues/223)) ([057e56e](https://github.com/andymai/stackchan-kai/commit/057e56e5d3ae8b585858fdd0b963a836ae72232b))
* **core:** expand emotion palette with 7 new variants ([#216](https://github.com/andymai/stackchan-kai/issues/216)) ([21f6b20](https://github.com/andymai/stackchan-kai/commit/21f6b20dd497f82f8f9efbda134b87869e5f69f4))
* **core:** face-level Thinking state across the sidecar round-trip ([#394](https://github.com/andymai/stackchan-kai/issues/394)) ([4a3fdfd](https://github.com/andymai/stackchan-kai/commit/4a3fdfddab93f4b3af024725b314072fdff4e577))
* **core:** HeadFromBodyGesture — randomized head nudge on swipe / press ([#285](https://github.com/andymai/stackchan-kai/issues/285)) ([1b8f5da](https://github.com/andymai/stackchan-kai/commit/1b8f5daf9c570ad25a8211997c7ca4e5edb2fbb6))
* **core:** mood presets + closed-eye smile on Petted ([#219](https://github.com/andymai/stackchan-kai/issues/219)) ([03c4a51](https://github.com/andymai/stackchan-kai/commit/03c4a51583f7f029de272014dad69faf81a0a984))
* **core:** rounded-square eyes, smile-arc closed eye, gradient cheeks ([#357](https://github.com/andymai/stackchan-kai/issues/357)) ([89d8f8a](https://github.com/andymai/stackchan-kai/commit/89d8f8a3cb5d5f93cc0d50d22ebce89c2f8837c2))
* **core:** speech-bubble overlay primitive ([#240](https://github.com/andymai/stackchan-kai/issues/240)) ([fe98f66](https://github.com/andymai/stackchan-kai/commit/fe98f66d8e8185b55a0e8e7e6adf9763cd519c23))
* dance choreography — POST /dance keyframe stream + DancePlayer modifier ([#288](https://github.com/andymai/stackchan-kai/issues/288)) ([2695ed0](https://github.com/andymai/stackchan-kai/commit/2695ed06de7679d856f3685fc76d184958501951))
* face geometry presets — POST /face-geometry + selectable silhouettes ([#290](https://github.com/andymai/stackchan-kai/issues/290)) ([cbe2d4f](https://github.com/andymai/stackchan-kai/commit/cbe2d4f1f354ae0d534e1718f5cc0272b1fa1ef0))
* **ota:** sign firmware updates with SLH-DSA as well as Ed25519 ([#701](https://github.com/andymai/stackchan-kai/issues/701)) ([de8652f](https://github.com/andymai/stackchan-kai/commit/de8652f9d0ff90bbbca5ae872b3376448df8fa6f))
* **sim:** offline STACKCHAN.RON appearance CLI ([#569](https://github.com/andymai/stackchan-kai/issues/569)) ([9792aa3](https://github.com/andymai/stackchan-kai/commit/9792aa312daeb75dca97ec5b547e5ad415340c45))
* **sim:** sc-ota signer and just recipes for POST /firmware/update ([#660](https://github.com/andymai/stackchan-kai/issues/660)) ([5475e62](https://github.com/andymai/stackchan-kai/commit/5475e62503ad0e9c20eb81727c0ce88dbc3d5bfd))


### Bug Fixes

* **core:** use slice fill for LED ring frame ([#629](https://github.com/andymai/stackchan-kai/issues/629)) ([abbac3f](https://github.com/andymai/stackchan-kai/commit/abbac3f0987b9d580bb599544187a4500a7c2436))
* **deps:** move the workspace crates to heapless 0.9.4 ([#681](https://github.com/andymai/stackchan-kai/issues/681)) ([438f6aa](https://github.com/andymai/stackchan-kai/commit/438f6aa0072d6493171c3aba8e68cc194d1d3d21))
* restore the sc-ota bin gate and keep bindgen off host include dirs ([#668](https://github.com/andymai/stackchan-kai/issues/668)) ([28221b6](https://github.com/andymai/stackchan-kai/commit/28221b6712f7d02f19fa30ccec22eb8fb5fd6307))
* **sim:** show the --ssid flag of sc-config and refuse an empty value ([#706](https://github.com/andymai/stackchan-kai/issues/706)) ([eadf8ce](https://github.com/andymai/stackchan-kai/commit/eadf8cecb46d4074337f7090703992b996536113))

## [0.25.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.7...stackchan-sim-v0.25.0) (2026-12-28)


### ⚠ BREAKING CHANGES

* **ota:** Flash each robot one time over USB before the next update over the network. A robot with older firmware refuses a new image with status 400. Export the new STACKCHAN_OTA_PUBLIC_KEY that `just ota pubkey <key>` prints, and then run `just fmr`.

### Features

* **ota:** sign firmware updates with SLH-DSA as well as Ed25519 ([#701](https://github.com/andymai/stackchan-kai/issues/701)) ([de8652f](https://github.com/andymai/stackchan-kai/commit/de8652f9d0ff90bbbca5ae872b3376448df8fa6f))

## [0.24.7](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.6...stackchan-sim-v0.24.7) (2026-12-28)

## [0.24.6](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.5...stackchan-sim-v0.24.6) (2026-12-27)

## [0.24.5](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.4...stackchan-sim-v0.24.5) (2026-12-27)

## [0.24.4](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.3...stackchan-sim-v0.24.4) (2026-12-27)


### Bug Fixes

* **sim:** show the --ssid flag of sc-config and refuse an empty value ([#706](https://github.com/andymai/stackchan-kai/issues/706)) ([eadf8ce](https://github.com/andymai/stackchan-kai/commit/eadf8cecb46d4074337f7090703992b996536113))

## [0.24.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.2...stackchan-sim-v0.24.3) (2026-11-29)


### Bug Fixes

* **deps:** move the workspace crates to heapless 0.9.4 ([#681](https://github.com/andymai/stackchan-kai/issues/681)) ([438f6aa](https://github.com/andymai/stackchan-kai/commit/438f6aa0072d6493171c3aba8e68cc194d1d3d21))

## [0.24.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.1...stackchan-sim-v0.24.2) (2026-11-02)


### Bug Fixes

* restore the sc-ota bin gate and keep bindgen off host include dirs ([#668](https://github.com/andymai/stackchan-kai/issues/668)) ([28221b6](https://github.com/andymai/stackchan-kai/commit/28221b6712f7d02f19fa30ccec22eb8fb5fd6307))

## [0.24.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.24.0...stackchan-sim-v0.24.1) (2026-10-25)

## [0.24.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.6...stackchan-sim-v0.24.0) (2026-10-25)


### Features

* **sim:** sc-ota signer and just recipes for POST /firmware/update ([#660](https://github.com/andymai/stackchan-kai/issues/660)) ([5475e62](https://github.com/andymai/stackchan-kai/commit/5475e62503ad0e9c20eb81727c0ce88dbc3d5bfd))

## [0.23.6](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.5...stackchan-sim-v0.23.6) (2026-10-25)

## [0.23.5](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.4...stackchan-sim-v0.23.5) (2026-08-24)


### Bug Fixes

* **core:** use slice fill for LED ring frame ([#629](https://github.com/andymai/stackchan-kai/issues/629)) ([abbac3f](https://github.com/andymai/stackchan-kai/commit/abbac3f0987b9d580bb599544187a4500a7c2436))

## [0.23.4](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.3...stackchan-sim-v0.23.4) (2026-07-10)

## [0.23.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.2...stackchan-sim-v0.23.3) (2026-07-10)

## [0.23.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.1...stackchan-sim-v0.23.2) (2026-07-10)

## [0.23.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.23.0...stackchan-sim-v0.23.1) (2026-06-13)

## [0.23.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.15...stackchan-sim-v0.23.0) (2026-05-29)


### Features

* **sim:** offline STACKCHAN.RON appearance CLI ([#569](https://github.com/andymai/stackchan-kai/issues/569)) ([9792aa3](https://github.com/andymai/stackchan-kai/commit/9792aa312daeb75dca97ec5b547e5ad415340c45))

## [0.22.15](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.14...stackchan-sim-v0.22.15) (2026-05-29)

## [0.22.14](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.13...stackchan-sim-v0.22.14) (2026-05-29)

## [0.22.13](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.12...stackchan-sim-v0.22.13) (2026-05-29)

## [0.22.12](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.11...stackchan-sim-v0.22.12) (2026-05-29)

## [0.22.11](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.10...stackchan-sim-v0.22.11) (2026-05-29)

## [0.22.10](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.9...stackchan-sim-v0.22.10) (2026-05-20)

## [0.22.9](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.8...stackchan-sim-v0.22.9) (2026-05-20)

## [0.22.8](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.7...stackchan-sim-v0.22.8) (2026-05-20)

## [0.22.7](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.6...stackchan-sim-v0.22.7) (2026-05-20)

## [0.22.6](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.5...stackchan-sim-v0.22.6) (2026-05-20)

## [0.22.5](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.4...stackchan-sim-v0.22.5) (2026-05-20)

## [0.22.4](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.3...stackchan-sim-v0.22.4) (2026-05-20)

## [0.22.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.2...stackchan-sim-v0.22.3) (2026-05-20)

## [0.22.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.1...stackchan-sim-v0.22.2) (2026-05-20)

## [0.22.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.22.0...stackchan-sim-v0.22.1) (2026-05-20)

## [0.22.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.21.0...stackchan-sim-v0.22.0) (2026-05-18)


### Features

* **core:** face-level Thinking state across the sidecar round-trip ([#394](https://github.com/andymai/stackchan-kai/issues/394)) ([4a3fdfd](https://github.com/andymai/stackchan-kai/commit/4a3fdfddab93f4b3af024725b314072fdff4e577))

## [0.21.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.20.4...stackchan-sim-v0.21.0) (2026-05-15)


### Features

* **core:** rounded-square eyes, smile-arc closed eye, gradient cheeks ([#357](https://github.com/andymai/stackchan-kai/issues/357)) ([89d8f8a](https://github.com/andymai/stackchan-kai/commit/89d8f8a3cb5d5f93cc0d50d22ebce89c2f8837c2))

## [0.20.4](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.20.3...stackchan-sim-v0.20.4) (2026-05-14)

## [0.20.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.20.2...stackchan-sim-v0.20.3) (2026-05-13)

## [0.20.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.20.1...stackchan-sim-v0.20.2) (2026-05-13)

## [0.20.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.20.0...stackchan-sim-v0.20.1) (2026-05-13)

## [0.20.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.19.0...stackchan-sim-v0.20.0) (2026-05-08)


### Features

* face geometry presets — POST /face-geometry + selectable silhouettes ([#290](https://github.com/andymai/stackchan-kai/issues/290)) ([cbe2d4f](https://github.com/andymai/stackchan-kai/commit/cbe2d4f1f354ae0d534e1718f5cc0272b1fa1ef0))

## [0.19.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.18.0...stackchan-sim-v0.19.0) (2026-05-08)


### Features

* dance choreography — POST /dance keyframe stream + DancePlayer modifier ([#288](https://github.com/andymai/stackchan-kai/issues/288)) ([2695ed0](https://github.com/andymai/stackchan-kai/commit/2695ed06de7679d856f3685fc76d184958501951))

## [0.18.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.17.4...stackchan-sim-v0.18.0) (2026-05-08)


### Features

* **core:** HeadFromBodyGesture — randomized head nudge on swipe / press ([#285](https://github.com/andymai/stackchan-kai/issues/285)) ([1b8f5da](https://github.com/andymai/stackchan-kai/commit/1b8f5daf9c570ad25a8211997c7ca4e5edb2fbb6))

## [0.17.4](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.17.3...stackchan-sim-v0.17.4) (2026-05-07)

## [0.17.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.17.2...stackchan-sim-v0.17.3) (2026-05-07)

## [0.17.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.17.1...stackchan-sim-v0.17.2) (2026-05-07)

## [0.17.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.17.0...stackchan-sim-v0.17.1) (2026-05-07)

## [0.17.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.16.3...stackchan-sim-v0.17.0) (2026-05-07)


### Features

* **core:** speech-bubble overlay primitive ([#240](https://github.com/andymai/stackchan-kai/issues/240)) ([fe98f66](https://github.com/andymai/stackchan-kai/commit/fe98f66d8e8185b55a0e8e7e6adf9763cd519c23))

## [0.16.3](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.16.2...stackchan-sim-v0.16.3) (2026-05-07)

## [0.16.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.16.1...stackchan-sim-v0.16.2) (2026-05-07)

## [0.16.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.16.0...stackchan-sim-v0.16.1) (2026-05-07)

## [0.16.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.15.0...stackchan-sim-v0.16.0) (2026-05-07)


### Features

* **core:** mood presets + closed-eye smile on Petted ([#219](https://github.com/andymai/stackchan-kai/issues/219)) ([03c4a51](https://github.com/andymai/stackchan-kai/commit/03c4a51583f7f029de272014dad69faf81a0a984))

## [0.15.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.14.0...stackchan-sim-v0.15.0) (2026-05-07)


### Features

* **core:** decorator overlay layer + 3 trigger modifiers ([#223](https://github.com/andymai/stackchan-kai/issues/223)) ([057e56e](https://github.com/andymai/stackchan-kai/commit/057e56e5d3ae8b585858fdd0b963a836ae72232b))

## [0.14.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.13.1...stackchan-sim-v0.14.0) (2026-05-07)


### Features

* **core:** expand emotion palette with 7 new variants ([#216](https://github.com/andymai/stackchan-kai/issues/216)) ([21f6b20](https://github.com/andymai/stackchan-kai/commit/21f6b20dd497f82f8f9efbda134b87869e5f69f4))

## [0.13.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.13.0...stackchan-sim-v0.13.1) (2026-05-01)

## [0.13.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.12.2...stackchan-sim-v0.13.0) (2026-04-30)


### Features

* **firmware:** BLE control-plane writes for audio + avatar ([#179](https://github.com/andymai/stackchan-kai/issues/179)) ([a290eb0](https://github.com/andymai/stackchan-kai/commit/a290eb0cd75a505844b9263c6cabaaaae8e84515))

## [0.12.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.12.1...stackchan-sim-v0.12.2) (2026-04-28)

## [0.12.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.12.0...stackchan-sim-v0.12.1) (2026-04-27)

## [0.12.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.11.1...stackchan-sim-v0.12.0) (2026-04-27)


### Features

* **firmware:** HTTP POST control plane (emotion, look-at, reset) ([#152](https://github.com/andymai/stackchan-kai/issues/152)) ([f2f9076](https://github.com/andymai/stackchan-kai/commit/f2f9076edb846f90381b75fbb991632f7331d8a0))

## [0.11.1](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.11.0...stackchan-sim-v0.11.1) (2026-04-26)

## [0.11.0](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.10.2...stackchan-sim-v0.11.0) (2026-04-26)


### Features

* **core:** dormant mode quiets head servos when nothing's happening ([#128](https://github.com/andymai/stackchan-kai/issues/128)) ([1d60ae9](https://github.com/andymai/stackchan-kai/commit/1d60ae902ed1cdb0d26129ede92105912e0aa70d))

## [0.10.2](https://github.com/andymai/stackchan-kai/compare/stackchan-sim-v0.10.1...stackchan-sim-v0.10.2) (2026-04-26)

## [0.10.1](https://github.com/andymai/stackchan-kai/compare/v0.10.0...v0.10.1) (2026-04-26)

## [0.10.0](https://github.com/andymai/stackchan-kai/compare/v0.9.7...v0.10.0) (2026-04-26)


### ⚠ BREAKING CHANGES

* engine architecture — Entity + Director + Modifier/Skill ([#90](https://github.com/andymai/stackchan-kai/issues/90))


### Features

* **sim:** end-to-end Director-driven sim tests for new skills + modifiers (LookAtSound #92, BodyGesture #101, Petting #102, Handling #105, StartleOnLoud #106, AttentionFromTracking #111, head + eye reactions #112)


### Refactors

* **sim:** route firmware-stack tests through Director ([#96](https://github.com/andymai/stackchan-kai/issues/96))
* apply naming convention sweep across the inventory ([#108](https://github.com/andymai/stackchan-kai/issues/108))

## [0.9.0](https://github.com/andymai/stackchan-kai/compare/v0.8.0...v0.9.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.8.0](https://github.com/andymai/stackchan-kai/compare/v0.7.1...v0.8.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.7.1](https://github.com/andymai/stackchan-kai/compare/v0.7.0...v0.7.1) (2026-04-25)

## [0.7.0](https://github.com/andymai/stackchan-kai/compare/v0.6.0...v0.7.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.6.0](https://github.com/andymai/stackchan-kai/compare/v0.5.0...v0.6.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.5.0](https://github.com/andymai/stackchan-kai/compare/v0.4.0...v0.5.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.4.0](https://github.com/andymai/stackchan-kai/compare/v0.3.0...v0.4.0) (2026-04-25)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([c21f9da](https://github.com/andymai/stackchan-kai/commit/c21f9da786472e94dbbe5e307dd052e172ebf646))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([9bc40a1](https://github.com/andymai/stackchan-kai/commit/9bc40a11b76108aad8a58af7a941a28fade5ea0c))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([14dcbd3](https://github.com/andymai/stackchan-kai/commit/14dcbd3be257175f0df973c5cb616c41d92c483b))


### Bug Fixes

* tilt calibration for offset-encoder unit + asymmetric range support ([#47](https://github.com/andymai/stackchan-kai/issues/47)) ([52b8c4d](https://github.com/andymai/stackchan-kai/commit/52b8c4d47477baf776c82446d02431d08d24f941))

## [0.3.0](https://github.com/andymai/stackchan-kai/compare/v0.2.1...v0.3.0) (2026-04-24)


### Features

* **core:** wire Emotion into a style-field pipeline with eased transitions ([bfd6a3a](https://github.com/andymai/stackchan-kai/commit/bfd6a3a168ad8f6bcece0e5bfc47f01e791ab8ff))
* **draw:** visibly render Mouth::mouth_open as growing ellipse ([#33](https://github.com/andymai/stackchan-kai/issues/33)) ([78fcbdd](https://github.com/andymai/stackchan-kai/commit/78fcbddaebbaa4cbb8b7aae4ce7dde2371c4e227))
* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([1caa3ce](https://github.com/andymai/stackchan-kai/commit/1caa3ced220093864b65f54dbba34cfe4a6a70c1))
* PY32 WS2812 LED ring + first output-sink path ([#20](https://github.com/andymai/stackchan-kai/issues/20)) ([fe5e598](https://github.com/andymai/stackchan-kai/commit/fe5e5989e6a8a2cee47e324a0ccf4479c336ba75))

## [0.2.1](https://github.com/andymai/stackchan-kai/compare/v0.2.0...v0.2.1) (2026-04-24)

## [0.2.0](https://github.com/andymai/stackchan-kai/compare/v0.1.0...v0.2.0) (2026-04-24)


### Features

* pan/tilt servo head motion (+aw9523 extract, pca9685 driver) ([#2](https://github.com/andymai/stackchan-kai/issues/2)) ([1caa3ce](https://github.com/andymai/stackchan-kai/commit/1caa3ced220093864b65f54dbba34cfe4a6a70c1))
