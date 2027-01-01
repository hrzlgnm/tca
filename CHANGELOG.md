# Changelog

## [0.14.3](https://github.com/hrzlgnm/tca/compare/v0.14.2...v0.14.3) (2027-01-01)


### Dependencies

* update dependency svelte to v5.63.1 ([#856](https://github.com/hrzlgnm/tca/issues/856)) ([feab50d](https://github.com/hrzlgnm/tca/commit/feab50dca1c8ad95ba85695f5d6f1c3cd2b96879))
* update rust crate hocon-parser to v1.14.5 ([#850](https://github.com/hrzlgnm/tca/issues/850)) ([34e7892](https://github.com/hrzlgnm/tca/commit/34e7892e760443bb5e80ac521c1bd564523df9b4))
* update rust crate hocon-parser to v1.14.6 ([#853](https://github.com/hrzlgnm/tca/issues/853)) ([38ea6d1](https://github.com/hrzlgnm/tca/commit/38ea6d1f93648536af5451fbe92d661a367294f5))
* update rust crate hocon-parser to v1.15.0 ([#855](https://github.com/hrzlgnm/tca/issues/855)) ([a9c723b](https://github.com/hrzlgnm/tca/commit/a9c723b56f7af5c8ebf02439e605ffa3da7c1db8))
* update rust crate jiff to v1.2.0 ([#854](https://github.com/hrzlgnm/tca/issues/854)) ([93c0418](https://github.com/hrzlgnm/tca/commit/93c0418eb125e5a58925fcb9f2cb98eefc271171))
* update taiki-e/install-action action to v2.91.15 ([#851](https://github.com/hrzlgnm/tca/issues/851)) ([3286f7b](https://github.com/hrzlgnm/tca/commit/3286f7b0096243e42c278fc8dff9db7ddac661ae))
* update taiki-e/install-action action to v2.91.16 ([#857](https://github.com/hrzlgnm/tca/issues/857)) ([7ac44df](https://github.com/hrzlgnm/tca/commit/7ac44df68b5ec67ca785f9c9521264362a881cdf))

## [0.14.2](https://github.com/hrzlgnm/tca/compare/v0.14.1...v0.14.2) (2026-12-31)


### Dependencies

* lock file maintenance ([#849](https://github.com/hrzlgnm/tca/issues/849)) ([e0eb64b](https://github.com/hrzlgnm/tca/commit/e0eb64b741c8adef5bc9cc70dca95e97d952e217))
* update specta ([#848](https://github.com/hrzlgnm/tca/issues/848)) ([b25521a](https://github.com/hrzlgnm/tca/commit/b25521afda4c06c1afade0e6027aab6ac8f1efa1))
* update taiki-e/install-action action to v2.91.14 ([#839](https://github.com/hrzlgnm/tca/issues/839)) ([26ccf8e](https://github.com/hrzlgnm/tca/commit/26ccf8e9e34b2ea74b2cd1c966b952dfdd88271f))


### Continuous Integration

* anchor the release title match at its end ([#844](https://github.com/hrzlgnm/tca/issues/844)) ([9d73b05](https://github.com/hrzlgnm/tca/commit/9d73b05c794b68567289c6c3b58ca613064e7178))
* group the specta crates in Renovate ([#846](https://github.com/hrzlgnm/tca/issues/846)) ([f3a8341](https://github.com/hrzlgnm/tca/commit/f3a8341e9ee1acfe76520fb4a5b60cc55d8f2ef8))
* require the full release title to skip CI ([#841](https://github.com/hrzlgnm/tca/issues/841)) ([d8bae17](https://github.com/hrzlgnm/tca/commit/d8bae17ea98da4b86a1386b01335af780e2205eb))
* skip the code jobs for Renovate config changes ([#847](https://github.com/hrzlgnm/tca/issues/847)) ([ff19183](https://github.com/hrzlgnm/tca/commit/ff19183bafbc13f7a9cfcffb12cb80c631f99963))

## [0.14.1](https://github.com/hrzlgnm/tca/compare/v0.14.0...v0.14.1) (2026-12-30)


### Bug Fixes

* **accounts:** keep the subscription field in view once the lists load ([#830](https://github.com/hrzlgnm/tca/issues/830)) ([0905cde](https://github.com/hrzlgnm/tca/commit/0905cde1c43976bf8b1dc363adcd8564e1a0ce2e))


### Dependencies

* lock file maintenance ([#831](https://github.com/hrzlgnm/tca/issues/831)) ([563685e](https://github.com/hrzlgnm/tca/commit/563685ed72d5351f4380e503744eb1053d799e26))
* update dependency cargo-nextest to v0.9.155 ([#827](https://github.com/hrzlgnm/tca/issues/827)) ([bc5e5f4](https://github.com/hrzlgnm/tca/commit/bc5e5f4457fc50181bb19770b01f2e0f8388861e))
* update rust crate serde_json to v1.0.158 ([#838](https://github.com/hrzlgnm/tca/issues/838)) ([6e934e8](https://github.com/hrzlgnm/tca/commit/6e934e8477ef17943a63dfd1a9a0518de4f97d63))
* update taiki-e/install-action action to v2.91.13 ([#828](https://github.com/hrzlgnm/tca/issues/828)) ([9a74609](https://github.com/hrzlgnm/tca/commit/9a74609718a6f5e99c5a0cd10809e1e7c568b0fc))


### Tests

* **bindings:** notice outdated bindings in a normal test run ([#834](https://github.com/hrzlgnm/tca/issues/834)) ([b73802f](https://github.com/hrzlgnm/tca/commit/b73802fafb559152dd468af9bbdd8021aac9bc63))
* **core:** cover refusals and failures of import, Reminders, tracking and Pending changes ([#835](https://github.com/hrzlgnm/tca/issues/835)) ([5c19309](https://github.com/hrzlgnm/tca/commit/5c193096c42a5e38e834714bf57e340008baf1df))
* **i18n:** check that every message shows what it was given ([#833](https://github.com/hrzlgnm/tca/issues/833)) ([6e5abc2](https://github.com/hrzlgnm/tca/commit/6e5abc296fececc9774ab3c3c0e54cd755ac86a4))
* **ui:** cover failures and keyboard paths of the dialogs and pickers ([#836](https://github.com/hrzlgnm/tca/issues/836)) ([7a7f42b](https://github.com/hrzlgnm/tca/commit/7a7f42b7d59c3bb8aeaf99eaac57edb08c611f92))
* **week:** cover refusals, failures and keyboard paths of the Week view ([#837](https://github.com/hrzlgnm/tca/issues/837)) ([3d7ae61](https://github.com/hrzlgnm/tca/commit/3d7ae6151bd2f0287d673e07838b00c6670be6f4))

## [0.14.0](https://github.com/hrzlgnm/tca/compare/v0.13.0...v0.14.0) (2026-12-29)


### Features

* **update:** offer a restart once pacman replaced the running tca ([#825](https://github.com/hrzlgnm/tca/issues/825)) ([eea68d1](https://github.com/hrzlgnm/tca/commit/eea68d12cdb0273a6adcded363ad2162273c9f59))

## [0.13.0](https://github.com/hrzlgnm/tca/compare/v0.12.0...v0.13.0) (2026-12-29)


### Features

* **i18n:** word desktop notifications in the interface's language ([#820](https://github.com/hrzlgnm/tca/issues/820)) ([ed0f176](https://github.com/hrzlgnm/tca/commit/ed0f17665396d230fe643906ee2a58f79731bfcd))
* **tracking:** reduce Target hours by Absences and Nonbusiness days ([#818](https://github.com/hrzlgnm/tca/issues/818)) ([955acb8](https://github.com/hrzlgnm/tca/commit/955acb841d7239ac152efb1d115b250639e83143))


### Bug Fixes

* **i18n:** tell repeat rules in the interface's language ([#819](https://github.com/hrzlgnm/tca/issues/819)) ([2de8ba9](https://github.com/hrzlgnm/tca/commit/2de8ba9a8a9d4bfc169a7be7ec39e09ad3283ea1))
* **tracking:** stop a booking from warning about overlapping itself ([#817](https://github.com/hrzlgnm/tca/issues/817)) ([955a7b4](https://github.com/hrzlgnm/tca/commit/955a7b4df60f9c956c1d703b2308da8916e28fac))


### Dependencies

* lock file maintenance ([#823](https://github.com/hrzlgnm/tca/issues/823)) ([6ca56cf](https://github.com/hrzlgnm/tca/commit/6ca56cf55c98a1d6c1a9c70304200c7f163fb96d))
* update ghcr.io/hrzlgnm/tauri-builder-arch-aur:v1 docker digest to 2901aa1 ([#814](https://github.com/hrzlgnm/tca/issues/814)) ([b434ac3](https://github.com/hrzlgnm/tca/commit/b434ac3b4e83a01f13c0705a4036423a03bf6047))
* update rust crate reqwest to v0.13.6 ([#822](https://github.com/hrzlgnm/tca/issues/822)) ([782a5ea](https://github.com/hrzlgnm/tca/commit/782a5ea008519b294f41eab35d121a50c8fe7c9f))

## [0.12.0](https://github.com/hrzlgnm/tca/compare/v0.11.0...v0.12.0) (2026-12-28)


### Features

* **update:** add Check for updates to the command palette ([#812](https://github.com/hrzlgnm/tca/issues/812)) ([5aab54b](https://github.com/hrzlgnm/tca/commit/5aab54becefb9900392c0a932eacb4b1253e4043))

## [0.11.0](https://github.com/hrzlgnm/tca/compare/v0.10.1...v0.11.0) (2026-12-28)


### Features

* **invitations:** discard a Reply that failed ([#798](https://github.com/hrzlgnm/tca/issues/798)) ([398485c](https://github.com/hrzlgnm/tca/commit/398485c55c6f1237c49b7d977cccb943645e33d9))
* **sync:** reload the Calendar after discarding a change ([#802](https://github.com/hrzlgnm/tca/issues/802)) ([cdc3c16](https://github.com/hrzlgnm/tca/commit/cdc3c1657f2052a674af7aa633d9c1838b19e8ef))


### Bug Fixes

* **invitations:** an undelivered Reply is no problem once the Event is over ([#804](https://github.com/hrzlgnm/tca/issues/804)) ([3057474](https://github.com/hrzlgnm/tca/commit/30574743071b85637a3af92b9fe302eff8ecf5c7))
* **reminders:** keep Reminders on time during a large sync ([#787](https://github.com/hrzlgnm/tca/issues/787)) ([c9786c5](https://github.com/hrzlgnm/tca/commit/c9786c5a28731cf45d44a6c0c7c48698b7aa901f))
* **sync:** send a delete that waits behind a Conflict ([#792](https://github.com/hrzlgnm/tca/issues/792)) ([d4fc5e9](https://github.com/hrzlgnm/tca/commit/d4fc5e999cc2517efc2ecedd8802ae49a36828f9))
* **week:** keep the front Event visible when the one behind it is selected ([#807](https://github.com/hrzlgnm/tca/issues/807)) ([72117ff](https://github.com/hrzlgnm/tca/commit/72117ff8f856ed5b9c822a6f29fcefa9cc30e83f))


### Performance Improvements

* **store:** read only the needed Events while changes are pending ([#796](https://github.com/hrzlgnm/tca/issues/796)) ([1bb6dea](https://github.com/hrzlgnm/tca/commit/1bb6dea69eec8e5fabb8b261a18aae21b5f4dcdc))
* **sync:** drop the getctag check before each Calendar's sync ([#789](https://github.com/hrzlgnm/tca/issues/789)) ([60826b6](https://github.com/hrzlgnm/tca/commit/60826b6bb8adc3135aff4b18f9a841e1e948bdc3))
* **sync:** fetch changed Events in batches with calendar-multiget ([#786](https://github.com/hrzlgnm/tca/issues/786)) ([12a6588](https://github.com/hrzlgnm/tca/commit/12a6588310b6fdf24844906dc9ad87a44a79a25d))


### Dependencies

* lock file maintenance ([#808](https://github.com/hrzlgnm/tca/issues/808)) ([b6cf12b](https://github.com/hrzlgnm/tca/commit/b6cf12ba090fc7043cdbcb488de6fd3e07529bca))
* update dependency @fontsource-variable/geist to v6 ([#795](https://github.com/hrzlgnm/tca/issues/795)) ([1bd744f](https://github.com/hrzlgnm/tca/commit/1bd744fd5e81eb41d7e7eb7fbf267ca8db93e0d9))
* update taiki-e/install-action action to v2.91.12 ([#794](https://github.com/hrzlgnm/tca/issues/794)) ([c4da5c8](https://github.com/hrzlgnm/tca/commit/c4da5c80c781509a8d5948e390f0ba492ca64d0b))


### Documentation

* **sync:** research the slow check before each SOGo sync ([#785](https://github.com/hrzlgnm/tca/issues/785)) ([24515a4](https://github.com/hrzlgnm/tca/commit/24515a4b36d389df82c36b655c1a7cae6e1f2f1b))

## [0.10.1](https://github.com/hrzlgnm/tca/compare/v0.10.0...v0.10.1) (2026-12-28)


### Bug Fixes

* **invitations:** read SOGo's free/busy answers again ([#780](https://github.com/hrzlgnm/tca/issues/780)) ([05f8ff3](https://github.com/hrzlgnm/tca/commit/05f8ff3a0640f58b3feb2dd3214603291a935f8f))

## [0.10.0](https://github.com/hrzlgnm/tca/compare/v0.9.0...v0.10.0) (2026-12-28)


### Features

* **week:** repeat an Event every workday ([#778](https://github.com/hrzlgnm/tca/issues/778)) ([1bf9e27](https://github.com/hrzlgnm/tca/commit/1bf9e27b0253929c43afe6f421bfbeb6c98cb58d))


### Dependencies

* lock file maintenance ([#779](https://github.com/hrzlgnm/tca/issues/779)) ([2340a10](https://github.com/hrzlgnm/tca/commit/2340a1014054bd32e9d7ee3564afc8cc5e01d58a))
* update pnpm to v12.31.0 ([#776](https://github.com/hrzlgnm/tca/issues/776)) ([77feff3](https://github.com/hrzlgnm/tca/commit/77feff32fc84c68a0cff7753b771a10776c3357f))
* update taiki-e/install-action action to v2.91.11 ([#774](https://github.com/hrzlgnm/tca/issues/774)) ([67ea44e](https://github.com/hrzlgnm/tca/commit/67ea44e05501badaa32d30ad17035603277494a6))

## [0.9.0](https://github.com/hrzlgnm/tca/compare/v0.8.0...v0.9.0) (2026-12-27)


### Features

* **about:** show the app version in an About dialog ([#768](https://github.com/hrzlgnm/tca/issues/768)) ([b1a65a2](https://github.com/hrzlgnm/tca/commit/b1a65a2b5a9a3a85df3018d8da611722de4f9607))
* **week:** show the keyboard shortcuts with ? ([#766](https://github.com/hrzlgnm/tca/issues/766)) ([da8bae0](https://github.com/hrzlgnm/tca/commit/da8bae02c4c2f9cef93d6ecec2cffbea498dc42d))


### Dependencies

* lock file maintenance ([#771](https://github.com/hrzlgnm/tca/issues/771)) ([e13cade](https://github.com/hrzlgnm/tca/commit/e13cadebc5d0dcb587fb4b4c2704baa507b412d2))


### Continuous Integration

* skip CI after a release-please release is merged ([#770](https://github.com/hrzlgnm/tca/issues/770)) ([318d79b](https://github.com/hrzlgnm/tca/commit/318d79b815fe3c97e8762c1f32827d1bdaafb4c7))

## [0.8.0](https://github.com/hrzlgnm/tca/compare/v0.7.0...v0.8.0) (2026-12-27)


### Features

* **week:** copy and paste Events and Time entries with Ctrl+C and Ctrl+V ([#762](https://github.com/hrzlgnm/tca/issues/762)) ([6c12a49](https://github.com/hrzlgnm/tca/commit/6c12a4986afc873ae6bffe84b3eccdb519ef9d76))


### Bug Fixes

* **week:** keep a duplicated Event's class, Categories and Reminders ([#760](https://github.com/hrzlgnm/tca/issues/760)) ([1469ac6](https://github.com/hrzlgnm/tca/commit/1469ac61a2abc4dc423e073b880bce509d4fc923))

## [0.7.0](https://github.com/hrzlgnm/tca/compare/v0.6.2...v0.7.0) (2026-12-27)


### Features

* **i18n:** support German for the interface, tray and shell labels ([#751](https://github.com/hrzlgnm/tca/issues/751)) ([8b1e409](https://github.com/hrzlgnm/tca/commit/8b1e4093536c459b585ab214968af5bdd3b9fc22))
* **tray:** replace the status menu item with sync-state tray icons ([#757](https://github.com/hrzlgnm/tca/issues/757)) ([c70d1bb](https://github.com/hrzlgnm/tca/commit/c70d1bb8c7a85ecf3f96b70f027a0af0012b0acb))


### Bug Fixes

* **week:** wrap the week header in a narrow window ([#756](https://github.com/hrzlgnm/tca/issues/756)) ([1180598](https://github.com/hrzlgnm/tca/commit/1180598ddacf6dff220a995efeb747bd7a8d0008))


### Dependencies

* lock file maintenance ([#758](https://github.com/hrzlgnm/tca/issues/758)) ([97479d3](https://github.com/hrzlgnm/tca/commit/97479d3ff22181a008a472e6857d77e6f9ca65ca))
* update dependency vite to v8.4.6 ([#755](https://github.com/hrzlgnm/tca/issues/755)) ([943babf](https://github.com/hrzlgnm/tca/commit/943babf9f6e50e1d4ea75582c44d26e61d1b31c2))

## [0.6.2](https://github.com/hrzlgnm/tca/compare/v0.6.1...v0.6.2) (2026-12-26)


### Bug Fixes

* **tray:** show "tca (dev)" as the tray tooltip for dev builds ([#747](https://github.com/hrzlgnm/tca/issues/747)) ([af18376](https://github.com/hrzlgnm/tca/commit/af18376fc741a3b3532325fdbbfa915b7658b534))


### Dependencies

* lock file maintenance ([#749](https://github.com/hrzlgnm/tca/issues/749)) ([d0ffca2](https://github.com/hrzlgnm/tca/commit/d0ffca23b8f8b0557f539eee1b9261eb0f318aac))

## [0.6.1](https://github.com/hrzlgnm/tca/compare/v0.6.0...v0.6.1) (2026-12-26)


### Bug Fixes

* **calendar:** move a Series' end by civil time like its Occurrences ([#744](https://github.com/hrzlgnm/tca/issues/744)) ([981934b](https://github.com/hrzlgnm/tca/commit/981934bcc39cdb540dbf9ce6574f09d11a8f9ade))
* **reminders:** keep Reminders when the Reminder window moves ([#740](https://github.com/hrzlgnm/tca/issues/740)) ([0a7c420](https://github.com/hrzlgnm/tca/commit/0a7c420263505a12093b5924f06760c571a93b2b))
* **sync:** say what really happened when a Calendar can't be read ([#725](https://github.com/hrzlgnm/tca/issues/725)) ([6f0463d](https://github.com/hrzlgnm/tca/commit/6f0463ddb372650ab947e7798097aa658f20d1e2))


### Dependencies

* lock file maintenance ([#743](https://github.com/hrzlgnm/tca/issues/743)) ([a616952](https://github.com/hrzlgnm/tca/commit/a6169528a4b2608c881e38d9e57e0f3eaa9b54b7))
* update hrzlgnm/actions action to v2.17.0 ([#745](https://github.com/hrzlgnm/tca/issues/745)) ([4a2585e](https://github.com/hrzlgnm/tca/commit/4a2585e8273b8e5c3f52aaa74e047b53e86ae0e1))
* update taiki-e/install-action action to v2.91.10 ([#742](https://github.com/hrzlgnm/tca/issues/742)) ([58d26de](https://github.com/hrzlgnm/tca/commit/58d26de564c8ca012f18e7c53ef2913b4d404700))


### Code Refactoring

* **calendar:** split how a new Event is checked and composed ([#735](https://github.com/hrzlgnm/tca/issues/735)) ([4317fda](https://github.com/hrzlgnm/tca/commit/4317fdafa7525dca2329b2c6e67645b9be1356a0))
* **calendar:** split how a repeat rule is told in words ([#727](https://github.com/hrzlgnm/tca/issues/727)) ([a529694](https://github.com/hrzlgnm/tca/commit/a529694bec42677a8fe377e235f9fa61613c79e3))
* **calendar:** split how a Series edit reaches its Overrides ([#729](https://github.com/hrzlgnm/tca/issues/729)) ([fa50f68](https://github.com/hrzlgnm/tca/commit/fa50f68eaa9a60e3098d2989552a4b31c1c18ac7))
* **calendar:** split how one Occurrence gets its Override ([#731](https://github.com/hrzlgnm/tca/issues/731)) ([95ddd1b](https://github.com/hrzlgnm/tca/commit/95ddd1bb88c6ed826a467753016a57cb728ecb39))
* **core:** split how a Pending change is discarded ([#737](https://github.com/hrzlgnm/tca/issues/737)) ([eee8646](https://github.com/hrzlgnm/tca/commit/eee86463d4e7862b262240bc7ed3ffef92d58b13))
* **core:** split how a stored change is read ([#736](https://github.com/hrzlgnm/tca/issues/736)) ([dc845eb](https://github.com/hrzlgnm/tca/commit/dc845eb2d8931f91c6bcbdcdee306e9dbb2670bd))
* **core:** split how an Undo takes a change back ([#738](https://github.com/hrzlgnm/tca/issues/738)) ([a211666](https://github.com/hrzlgnm/tca/commit/a211666deece0d8cea7a7153468bf033f9fea406))
* **reminders:** split how due Reminders are found ([#734](https://github.com/hrzlgnm/tca/issues/734)) ([b3449f1](https://github.com/hrzlgnm/tca/commit/b3449f12b08b52265906e86897c0bc982b8e31f3))
* **reminders:** split how stored Reminder firings are read ([#733](https://github.com/hrzlgnm/tca/issues/733)) ([f673323](https://github.com/hrzlgnm/tca/commit/f673323bb1cbb52ffa744783d2611791eb36b4c5))
* **sync:** decide background runs and Reminder notifications without the app ([#717](https://github.com/hrzlgnm/tca/issues/717)) ([bb24fe9](https://github.com/hrzlgnm/tca/commit/bb24fe96ad7f4fbf4fb498383fd99c37fe401cd7))
* **sync:** split how a reconcile settles each resource ([#732](https://github.com/hrzlgnm/tca/issues/732)) ([34c05ae](https://github.com/hrzlgnm/tca/commit/34c05ae8a56e88492944a3116406deb7cc2e9ab8))
* **sync:** split the push of a delete into its phases ([#718](https://github.com/hrzlgnm/tca/issues/718)) ([6c840f4](https://github.com/hrzlgnm/tca/commit/6c840f4cdd88521405787646a5dafe97d757f0ec))
* **sync:** split the push of a Move into its phases ([#723](https://github.com/hrzlgnm/tca/issues/723)) ([476249e](https://github.com/hrzlgnm/tca/commit/476249e1db1cf0c14722b54981d87e7a0c29aee2))
* **sync:** split the push of a rejoined Series into its phases ([#719](https://github.com/hrzlgnm/tca/issues/719)) ([57f51a2](https://github.com/hrzlgnm/tca/commit/57f51a2708e423b8703151f6f46a38f1d4d96c9d))
* **sync:** split the push of a Split into its phases ([#722](https://github.com/hrzlgnm/tca/issues/722)) ([609d1fa](https://github.com/hrzlgnm/tca/commit/609d1fa5b48fb21167e62e0588474c1f9808e537))
* **sync:** split the push of an edit into its phases ([#720](https://github.com/hrzlgnm/tca/issues/720)) ([348a1e3](https://github.com/hrzlgnm/tca/commit/348a1e31ebcbc998ccb3fab5a4b934c4597421e1))


### Tests

* cover error and label mappings where users and logs see them ([#714](https://github.com/hrzlgnm/tca/issues/714)) ([572b23e](https://github.com/hrzlgnm/tca/commit/572b23e628cec65547921e314867cd7ad08506e8))
* cover the failure paths of sync, replay, Replies and bookings ([#716](https://github.com/hrzlgnm/tca/issues/716)) ([0253334](https://github.com/hrzlgnm/tca/commit/025333488b9f2feed9bf67d5d5d61fdd8543d3c3))

## [0.6.0](https://github.com/hrzlgnm/tca/compare/v0.5.1...v0.6.0) (2026-12-25)


### Features

* **palette:** add Quit to the command palette ([#711](https://github.com/hrzlgnm/tca/issues/711)) ([f6c900c](https://github.com/hrzlgnm/tca/commit/f6c900c06b450317ba668ae09cc5e5ec5e6d564e))
* **undo:** redo the latest Undo ([#690](https://github.com/hrzlgnm/tca/issues/690)) ([e96e067](https://github.com/hrzlgnm/tca/commit/e96e067d489c84c177d7ad3ce7845a28aa13f49e))
* **undo:** undo and redo changes to a Series ([#691](https://github.com/hrzlgnm/tca/issues/691)) ([ae95693](https://github.com/hrzlgnm/tca/commit/ae95693304785d1c8cf822c246ad026c94bcfc2d))
* **undo:** undo Calendar moves and .ics imports ([#692](https://github.com/hrzlgnm/tca/issues/692)) ([d7c3524](https://github.com/hrzlgnm/tca/commit/d7c352407cb30b31c6689354cbd57a53704bd5b2))
* **undo:** undo changes to Meetings the user organizes ([#693](https://github.com/hrzlgnm/tca/issues/693)) ([3bd70f1](https://github.com/hrzlgnm/tca/commit/3bd70f1d0999686c43165d5d9974af9b63664624))
* **undo:** undo Clockodo Time entry changes ([#694](https://github.com/hrzlgnm/tca/issues/694)) ([e97f93e](https://github.com/hrzlgnm/tca/commit/e97f93ede05bb9fa050c413c1d4ba679a6443526))
* **undo:** undo creating, editing and deleting one-off Events ([#689](https://github.com/hrzlgnm/tca/issues/689)) ([2da6dda](https://github.com/hrzlgnm/tca/commit/2da6ddaaf20f17d7e7bc5cf1f4cb71e119441ac5))


### Dependencies

* lock file maintenance ([#713](https://github.com/hrzlgnm/tca/issues/713)) ([f724dd2](https://github.com/hrzlgnm/tca/commit/f724dd2dca9e9e0be7b38d6c4fdaf75a98d4cc6f))
* update taiki-e/install-action action to v2.91.9 ([#708](https://github.com/hrzlgnm/tca/issues/708)) ([8f1c360](https://github.com/hrzlgnm/tca/commit/8f1c36012aa0f2ab2876a6587ef2d5176ddac217))


### Documentation

* load AGENTS.md in Claude Code sessions ([#707](https://github.com/hrzlgnm/tca/issues/707)) ([207e7ff](https://github.com/hrzlgnm/tca/commit/207e7ff7d5552ed32cea380bb38111a831552cd3))


### Tests

* **sync:** cover push_move conflict and retry paths ([#703](https://github.com/hrzlgnm/tca/issues/703)) ([ed02b60](https://github.com/hrzlgnm/tca/commit/ed02b60f9e9fc83b2cb82809642d30942b30797f))


### Continuous Integration

* give the CRAP gate coverage paths it can match ([#710](https://github.com/hrzlgnm/tca/issues/710)) ([62d5de4](https://github.com/hrzlgnm/tca/commit/62d5de4dad68d51c867b8242627d522155844156))
* skip known complex functions in the CRAP gate ([#709](https://github.com/hrzlgnm/tca/issues/709)) ([e20d961](https://github.com/hrzlgnm/tca/commit/e20d96163cb8e7cf4cb73e3d8bbd2720604fd0de))
* use shared Tauri builder images ([#706](https://github.com/hrzlgnm/tca/issues/706)) ([761c3c9](https://github.com/hrzlgnm/tca/commit/761c3c9310fbc4a7ddd48cdb7dbc8efb882d9fbe))

## [0.5.1](https://github.com/hrzlgnm/tca/compare/v0.5.0...v0.5.1) (2026-12-25)


### Bug Fixes

* **attendees:** never add the user's own addresses to learned contacts ([#702](https://github.com/hrzlgnm/tca/issues/702)) ([f088b12](https://github.com/hrzlgnm/tca/commit/f088b128b60e43150cd0886f36cfdd167e908aed))


### Dependencies

* lock file maintenance ([#704](https://github.com/hrzlgnm/tca/issues/704)) ([1dc635f](https://github.com/hrzlgnm/tca/commit/1dc635f6098b8b26d1cb122d7deebc75d0e1c143))
* update dependency @sveltejs/vite-plugin-svelte to v7.4.0 ([#697](https://github.com/hrzlgnm/tca/issues/697)) ([b673863](https://github.com/hrzlgnm/tca/commit/b673863c4bfe491e07e0c65f74ab8dd7d9b76466))
* update dependency svelte-check to v4.8.2 ([#696](https://github.com/hrzlgnm/tca/issues/696)) ([a656fba](https://github.com/hrzlgnm/tca/commit/a656fba92b882fc6e77ec0ae182c5eb5fe5d9baf))
* update rust crate keyring-core to v1.1.1 ([#699](https://github.com/hrzlgnm/tca/issues/699)) ([4f081ce](https://github.com/hrzlgnm/tca/commit/4f081ce38918e5170d06aebdb3481a3493486102))

## [0.5.0](https://github.com/hrzlgnm/tca/compare/v0.4.0...v0.5.0) (2026-12-24)


### Features

* **attendees:** edit and delete learned contacts in Settings ([#686](https://github.com/hrzlgnm/tca/issues/686)) ([3d8bcaa](https://github.com/hrzlgnm/tca/commit/3d8bcaa4f48868562cad4a3b62771df3f3bbd10b))


### Dependencies

* update taiki-e/install-action action to v2.91.8 ([#688](https://github.com/hrzlgnm/tca/issues/688)) ([f5614d1](https://github.com/hrzlgnm/tca/commit/f5614d17f6acaedd70c279974c6ce7eee683d1e4))

## [0.4.0](https://github.com/hrzlgnm/tca/compare/v0.3.0...v0.4.0) (2026-12-24)


### Features

* **accounts:** add alias email addresses by hand ([#673](https://github.com/hrzlgnm/tca/issues/673)) ([7fa2747](https://github.com/hrzlgnm/tca/commit/7fa27470fa4e1a6a0170dfdde92fcd0513a0a14a))
* **calendar:** show the organizer's email address in the event popover ([#671](https://github.com/hrzlgnm/tca/issues/671)) ([aca1134](https://github.com/hrzlgnm/tca/commit/aca113477d84e3285839944e126ca205b56cb430))
* **reminders:** ask for days before and a time in a custom All-day Calendar Reminder ([#676](https://github.com/hrzlgnm/tca/issues/676)) ([20e81b0](https://github.com/hrzlgnm/tca/commit/20e81b0dabba32a02d2b3cbc2d05c09f494277b4))


### Dependencies

* lock file maintenance ([#684](https://github.com/hrzlgnm/tca/issues/684)) ([19c7a10](https://github.com/hrzlgnm/tca/commit/19c7a10c90f1cb0ebc3500ae71b356553a434bae))


### Documentation

* design a dependable Undo for V2 ([#675](https://github.com/hrzlgnm/tca/issues/675)) ([d5cf4e2](https://github.com/hrzlgnm/tca/commit/d5cf4e2998db788fd50f3a2b418a30ef99a3f97e))


### Build System

* raise the chunk size warning limit for the bundled dictionaries ([#668](https://github.com/hrzlgnm/tca/issues/668)) ([a64a8c5](https://github.com/hrzlgnm/tca/commit/a64a8c52374764d349a542e875aa3a319fa9b49d))


### Continuous Integration

* gate release PRs on a fully maximized Cargo.lock ([#667](https://github.com/hrzlgnm/tca/issues/667)) ([04d1349](https://github.com/hrzlgnm/tca/commit/04d1349df95150c0e577f5c12cf77759e626ad29))

## [0.3.0](https://github.com/hrzlgnm/tca/compare/v0.2.1...v0.3.0) (2026-12-24)


### Features

* **settings:** move Known words, Reminders and Categories into a Preferences tab ([#663](https://github.com/hrzlgnm/tca/issues/663)) ([f25fa76](https://github.com/hrzlgnm/tca/commit/f25fa76d4348d54725a581fbff484f31b0e2c82b))
* **ui:** widen the Account setup surfaces and put Add calendar first ([#658](https://github.com/hrzlgnm/tca/issues/658)) ([268d4d1](https://github.com/hrzlgnm/tca/commit/268d4d1cb4962c14fd5582322ff0aa99b3d68dc5))
* **update:** auto-update .deb installs with the Tauri updater ([#657](https://github.com/hrzlgnm/tca/issues/657)) ([012471c](https://github.com/hrzlgnm/tca/commit/012471c09a7e645be2f3f53e66640cae8c9e6b8d))


### Bug Fixes

* **accounts:** keep the Accounts popover usable in a half-screen window ([#660](https://github.com/hrzlgnm/tca/issues/660)) ([cb5b839](https://github.com/hrzlgnm/tca/commit/cb5b839d5b5e586986c3a58eca43fbdc750fc54b))
* **attendees:** keep learned contacts unique per address and name ([#665](https://github.com/hrzlgnm/tca/issues/665)) ([168fd5b](https://github.com/hrzlgnm/tca/commit/168fd5b904816308f2dc265a3ab68515c5bb1747))
* **ui:** size ListPicker menus to their widest choice ([#662](https://github.com/hrzlgnm/tca/issues/662)) ([432b8eb](https://github.com/hrzlgnm/tca/commit/432b8eb2965cb9b852ac158389280b9766890d32))


### Dependencies

* update dependency vite to v8.4.5 ([#652](https://github.com/hrzlgnm/tca/issues/652)) ([9defb76](https://github.com/hrzlgnm/tca/commit/9defb76ffffc617c0d8104144b3d490677e5f6eb))
* update ghcr.io/hrzlgnm/mdns-browser-ubuntu-builder:v1 docker digest to c184d05 ([#650](https://github.com/hrzlgnm/tca/issues/650)) ([9f991e0](https://github.com/hrzlgnm/tca/commit/9f991e04f662258f7599217a767ed1fe305ca663))


### Documentation

* add status badges to the README ([#644](https://github.com/hrzlgnm/tca/issues/644)) ([13f8a7f](https://github.com/hrzlgnm/tca/commit/13f8a7fbd9a50fb451dd38bdf37fc062dab11b7d))


### Continuous Integration

* install gpg so the Rust coverage reaches Codecov ([#648](https://github.com/hrzlgnm/tca/issues/648)) ([35b7163](https://github.com/hrzlgnm/tca/commit/35b7163588d554c397c41b3ba72020ca5f346e18))
* remove the gpg installation from the Rust coverage job ([#651](https://github.com/hrzlgnm/tca/issues/651)) ([84f4302](https://github.com/hrzlgnm/tca/commit/84f43023717e9ff4b5416ea11cbad80b696188e2))
* report test coverage to Codecov ([#647](https://github.com/hrzlgnm/tca/issues/647)) ([d8c5346](https://github.com/hrzlgnm/tca/commit/d8c5346b2a11bb76ee331489c16ae3884d3711dd))
* run the Rust tests with cargo-nextest ([#666](https://github.com/hrzlgnm/tca/issues/666)) ([0cc28a4](https://github.com/hrzlgnm/tca/commit/0cc28a456fb90d53672c0aa3beb46177bdf92730))

## [0.2.1](https://github.com/hrzlgnm/tca/compare/v0.2.0...v0.2.1) (2026-12-24)


### Build System

* shrink the release binary ([#642](https://github.com/hrzlgnm/tca/issues/642)) ([0c7be61](https://github.com/hrzlgnm/tca/commit/0c7be6188183a697de3058f4d7958e581dd84657))

## [0.2.0](https://github.com/hrzlgnm/tca/compare/v0.1.0...v0.2.0) (2026-12-24)


### Features

* **accounts:** add an Advanced checkbox to enter the server URL by hand ([#84](https://github.com/hrzlgnm/tca/issues/84)) ([1b26b90](https://github.com/hrzlgnm/tca/commit/1b26b9078afc4d2877ab808b30bbd5d29be17d46))
* **accounts:** Disabled Calendars and Display names ([#157](https://github.com/hrzlgnm/tca/issues/157)) ([da6ed23](https://github.com/hrzlgnm/tca/commit/da6ed23952e50ebca6ce12dd1ab863d288b51d82))
* **accounts:** dress Accounts fields in the app's field style ([#556](https://github.com/hrzlgnm/tca/issues/556)) ([dd5fa9d](https://github.com/hrzlgnm/tca/commit/dd5fa9d8b9c28a18e95678f661b06369d90ff8b8))
* **accounts:** move Calendar colour configuration to Accounts ([#261](https://github.com/hrzlgnm/tca/issues/261)) ([5c56e8e](https://github.com/hrzlgnm/tca/commit/5c56e8eb2582fb997b1506f8ec61a52a83cdbc1f))
* **accounts:** pick custom colours for Calendars and Categories ([#283](https://github.com/hrzlgnm/tca/issues/283)) ([c025682](https://github.com/hrzlgnm/tca/commit/c02568286fe8f4192c0bb5bfcc0be588923d25ed))
* **accounts:** set one global default Calendar for new Events ([#316](https://github.com/hrzlgnm/tca/issues/316)) ([92f8d8c](https://github.com/hrzlgnm/tca/commit/92f8d8c7e3f742ed1145f5b2988698f4b34785ca))
* add Account setup with keyring-only credentials ([#75](https://github.com/hrzlgnm/tca/issues/75)) ([a3cc78a](https://github.com/hrzlgnm/tca/commit/a3cc78aae53be02d4970775b48c1c61f71fb7139))
* **calendar-chrome:** shown/hidden Calendar visibility toggle in the legend ([#153](https://github.com/hrzlgnm/tca/issues/153)) ([8cff868](https://github.com/hrzlgnm/tca/commit/8cff868bcd3f784bd20bafdff13dc9bb195a8173))
* **calendar-chrome:** stored per-Calendar colour with legend swatch picker ([#147](https://github.com/hrzlgnm/tca/issues/147)) ([b4f06b0](https://github.com/hrzlgnm/tca/commit/b4f06b0aa77a163934236b6fa4fcc7a33e9e9ce7))
* **calendar:** add all-day creation and DST-fold editing ([#213](https://github.com/hrzlgnm/tca/issues/213)) ([1520ac0](https://github.com/hrzlgnm/tca/commit/1520ac0bb54e703d8cafc860afe594809f496032))
* **calendars:** discover read-only Calendars and block writes to them ([#117](https://github.com/hrzlgnm/tca/issues/117)) ([23301ab](https://github.com/hrzlgnm/tca/commit/23301abb0351546233a0d977b35c4db907272b26))
* **calendars:** per-Calendar default Reminder for new Events ([#342](https://github.com/hrzlgnm/tca/issues/342)) ([f973dc8](https://github.com/hrzlgnm/tca/commit/f973dc84459d5c16a7d17329574edc60fad90d91))
* **clockodo:** refresh the edit lock from Clockodo on startup ([#335](https://github.com/hrzlgnm/tca/issues/335)) ([801ad67](https://github.com/hrzlgnm/tca/commit/801ad671f0bedb1198125999085f2b8b194219ef))
* **core:** add the core ↔ UI contract ([#81](https://github.com/hrzlgnm/tca/issues/81)) ([8c38f39](https://github.com/hrzlgnm/tca/commit/8c38f393acd071494cab08c737697e0c2fa2f798))
* **core:** add the iCalendar seam and fixture corpus ([#67](https://github.com/hrzlgnm/tca/issues/67)) ([bb89647](https://github.com/hrzlgnm/tca/commit/bb89647f52ec98b6d5fdd60a222850f1e7298397))
* **core:** add the local store (SQLite, canonical raw + etag) ([#70](https://github.com/hrzlgnm/tca/issues/70)) ([093b8d3](https://github.com/hrzlgnm/tca/commit/093b8d3bc9574b1d448f53b41fbcea329f1bf491))
* **editing:** on-demand AI spell-check for Event and Time entry text ([#341](https://github.com/hrzlgnm/tca/issues/341)) ([d9fabbc](https://github.com/hrzlgnm/tca/commit/d9fabbc5f6ac48e742a5d478c03e25e3abf6b3b3))
* **editing:** persistent Known words for spell check ([#360](https://github.com/hrzlgnm/tca/issues/360)) ([7f0059c](https://github.com/hrzlgnm/tca/commit/7f0059cd242b29012e097f247f19b874009c99e5))
* **editing:** spell check for Event and Time entry text ([#320](https://github.com/hrzlgnm/tca/issues/320)) ([0769182](https://github.com/hrzlgnm/tca/commit/0769182b4ce3c0c148c232854fe6a129f5c12a06))
* **events:** create, view and edit Events from a popover ([#103](https://github.com/hrzlgnm/tca/issues/103)) ([061d4a8](https://github.com/hrzlgnm/tca/commit/061d4a879bf800a7766e49c89462eac5dfbd7645))
* **events:** create, view and edit Events from a popover ([#95](https://github.com/hrzlgnm/tca/issues/95)) ([029547c](https://github.com/hrzlgnm/tca/commit/029547ccff122ea3e673f8259f01a4c218a6f7bc))
* **icons:** add calendar and clock app artwork ([#201](https://github.com/hrzlgnm/tca/issues/201)) ([a5407af](https://github.com/hrzlgnm/tca/commit/a5407afc37c0953c01034414783d2422dc566fad))
* **import:** import .ics files and register as their handler ([#362](https://github.com/hrzlgnm/tca/issues/362)) ([2e557d4](https://github.com/hrzlgnm/tca/commit/2e557d446999901fc08dcb2d5675a5df111f3198))
* **invitations:** allow deleting Invitations ([#247](https://github.com/hrzlgnm/tca/issues/247)) ([f84b8d5](https://github.com/hrzlgnm/tca/commit/f84b8d516f0ab1e75bb6d11e70bdb7ceaa2182ab))
* **invitations:** answer Invitations with a Reply ([#273](https://github.com/hrzlgnm/tca/issues/273)) ([099c18c](https://github.com/hrzlgnm/tca/commit/099c18c992d4a07c3ccfb8580691203845a99f75))
* **invitations:** carry attendees and delivery state through the contract ([#560](https://github.com/hrzlgnm/tca/issues/560)) ([8ab2ff8](https://github.com/hrzlgnm/tca/commit/8ab2ff89870bd74df7dc8f2892e23e4e1a8df8f5))
* **invitations:** complete attendee addresses from past Events in the Calendar ([#595](https://github.com/hrzlgnm/tca/issues/595)) ([cbf4c83](https://github.com/hrzlgnm/tca/commit/cbf4c833f50d86613ce4d50c75d99c678db2a46f))
* **invitations:** edit attendees without disturbing the iCalendar ([#559](https://github.com/hrzlgnm/tca/issues/559)) ([23c0dbd](https://github.com/hrzlgnm/tca/commit/23c0dbd654cca1d155e772ca353a87cb2e98dfcf))
* **invitations:** find a time when the attendees are free ([#591](https://github.com/hrzlgnm/tca/issues/591)) ([3d850d2](https://github.com/hrzlgnm/tca/commit/3d850d258f196e099cab6b7210df14d389df6a48))
* **invitations:** guard the replay of organizer updates and Replies ([#561](https://github.com/hrzlgnm/tca/issues/561)) ([a608262](https://github.com/hrzlgnm/tca/commit/a608262fc59a032c8383c10e0268bf347d8caecf))
* **invitations:** handle cancellation, missing scheduling and scopes ([#564](https://github.com/hrzlgnm/tca/issues/564)) ([6fcde2c](https://github.com/hrzlgnm/tca/commit/6fcde2c501047f9ae9714540a8496f17e7cbc580))
* **invitations:** let ownership decide who may change a meeting ([#558](https://github.com/hrzlgnm/tca/issues/558)) ([6cb4cd3](https://github.com/hrzlgnm/tca/commit/6cb4cd3297adbb8458958b61261976b28410c1ab))
* **invitations:** let the organizer edit attendees in the popover ([#562](https://github.com/hrzlgnm/tca/issues/562)) ([b4889ca](https://github.com/hrzlgnm/tca/commit/b4889ca95927c09072ac9c119dc9d1cf27bad7de))
* **invitations:** mark an attendee as optional ([#590](https://github.com/hrzlgnm/tca/issues/590)) ([030316a](https://github.com/hrzlgnm/tca/commit/030316a8658a6d4e1f5ab39735bed200252bc408))
* **invitations:** point out a changed repeat and a split-off Series ([#587](https://github.com/hrzlgnm/tca/issues/587)) ([dd551da](https://github.com/hrzlgnm/tca/commit/dd551dae6c792c6c7e03bdcb6b474c52f529c702))
* **invitations:** point out when an Invitation's time or place changed ([#580](https://github.com/hrzlgnm/tca/issues/580)) ([268463b](https://github.com/hrzlgnm/tca/commit/268463b2f4f9c64e494297269e6ff7d0991c6de1))
* **invitations:** show the attendee's side of an Invitation in full ([#563](https://github.com/hrzlgnm/tca/issues/563)) ([2b012df](https://github.com/hrzlgnm/tca/commit/2b012df72684953cb57e1ae0b675af8190a7a7b9))
* **logging:** cover mutations, Pending changes and Reminders ([#606](https://github.com/hrzlgnm/tca/issues/606)) ([8463a34](https://github.com/hrzlgnm/tca/commit/8463a3493424714942ed1429e1df00da404b27be))
* **logging:** cover startup, accounts and Calendar discovery ([#604](https://github.com/hrzlgnm/tca/issues/604)) ([b129266](https://github.com/hrzlgnm/tca/commit/b129266ae346a50928b1c9cf6949d383f6194944))
* **logging:** cover sync runs and Conflict outcomes ([#605](https://github.com/hrzlgnm/tca/issues/605)) ([31fdf83](https://github.com/hrzlgnm/tca/commit/31fdf83336830532f26daacbc4c83a877f689466))
* **logging:** cover the Time tracker and forward frontend failures ([#607](https://github.com/hrzlgnm/tca/issues/607)) ([f1edd28](https://github.com/hrzlgnm/tca/commit/f1edd28b719ad545e990b02e563f371aa5ff97b0))
* **logging:** one structured sink owned by the shell ([#602](https://github.com/hrzlgnm/tca/issues/602)) ([123c458](https://github.com/hrzlgnm/tca/commit/123c4584d6c937554db422d67ddf41c296b7b8fc))
* **logging:** panic hook, diagnostic references and docs ([#608](https://github.com/hrzlgnm/tca/issues/608)) ([900de08](https://github.com/hrzlgnm/tca/commit/900de08668c6d8ac3b667810022d54933b45a98f))
* **logging:** redact by allowlist, never by blocklist ([#603](https://github.com/hrzlgnm/tca/issues/603)) ([252356e](https://github.com/hrzlgnm/tca/commit/252356e34a0e32be4ce4333a8be8aa50ae500006))
* **palette:** add New Time entry command ([#343](https://github.com/hrzlgnm/tca/issues/343)) ([9df800b](https://github.com/hrzlgnm/tca/commit/9df800b75a82ec2df56533a28f5538454f57a04b))
* **palette:** show every command shortcut in the palette row ([#358](https://github.com/hrzlgnm/tca/issues/358)) ([aa128d7](https://github.com/hrzlgnm/tca/commit/aa128d7149d6c04e2a0a04677d46cc12489fcf00))
* **reminders:** deliver desktop notifications ([#212](https://github.com/hrzlgnm/tca/issues/212)) ([68a4615](https://github.com/hrzlgnm/tca/commit/68a4615b8b872544364280fe58cfe7c98d79c426))
* **reminders:** offer day-based Reminders for All-day Events ([#223](https://github.com/hrzlgnm/tca/issues/223)) ([b772849](https://github.com/hrzlgnm/tca/commit/b7728499dc81954896e88c4320cf408b890bae99))
* **reminders:** open Reminders at their trigger time, not up to 15 s later ([#310](https://github.com/hrzlgnm/tca/issues/310)) ([01811ac](https://github.com/hrzlgnm/tca/commit/01811ace7db810dc5fb81cc59d5c13730de9f767))
* **reminders:** play a sound for Reminder notifications ([#557](https://github.com/hrzlgnm/tca/issues/557)) ([3b3af41](https://github.com/hrzlgnm/tca/commit/3b3af413adf48ad8257b1e6d0a55177669653dfd))
* **reminders:** remind for Events of Read-only Calendars and Subscriptions ([#383](https://github.com/hrzlgnm/tca/issues/383)) ([bdcbf5e](https://github.com/hrzlgnm/tca/commit/bdcbf5e7fc3b4b74e9efa340d838bf47749787b2))
* scaffold the Tauri 2 + Svelte 5 app, core crate, Radicale rig and CI ([#47](https://github.com/hrzlgnm/tca/issues/47)) ([1c565e0](https://github.com/hrzlgnm/tca/commit/1c565e0ae0e4ddbbaeb9cdb29d17911350cd037c))
* **series:** implement Series editing scopes, moves and Calendar moves ([#120](https://github.com/hrzlgnm/tca/issues/120)) ([abe8493](https://github.com/hrzlgnm/tca/commit/abe8493abb721f84f8f9e9d86b90ab8ebc7a94a9))
* **startup:** allow Time tracking without a CalDAV Account ([#352](https://github.com/hrzlgnm/tca/issues/352)) ([54df74b](https://github.com/hrzlgnm/tca/commit/54df74b27e42314f9edcf05de0ac743f98cca3bf))
* **startup:** show Loading accounts and reminders until both are ready ([#354](https://github.com/hrzlgnm/tca/issues/354)) ([47a5a94](https://github.com/hrzlgnm/tca/commit/47a5a941205768c195291b08507d3dd585efab65))
* **subscriptions:** subscribe to public ICS and CalDAV calendars ([#367](https://github.com/hrzlgnm/tca/issues/367)) ([a5b7db1](https://github.com/hrzlgnm/tca/commit/a5b7db1c5fa055fa90ee8f06b7084c2f9a2b0c4e))
* sv migrate class ([#577](https://github.com/hrzlgnm/tca/issues/577)) ([5234321](https://github.com/hrzlgnm/tca/commit/5234321ad2640bbf3f25a4b4d374b13a283f4298))
* sv migrate const ([#576](https://github.com/hrzlgnm/tca/issues/576)) ([ff2a03b](https://github.com/hrzlgnm/tca/commit/ff2a03bc5c898c8f4b26179df2a1a004bb3c0cfb))
* **sync:** add Pending-change replay + Conflicts ([#79](https://github.com/hrzlgnm/tca/issues/79)) ([0070426](https://github.com/hrzlgnm/tca/commit/00704267deeebebbc947fb8c6407d6957d22afc1))
* **sync:** add the CalDAV sync engine ([#76](https://github.com/hrzlgnm/tca/issues/76)) ([03d2f86](https://github.com/hrzlgnm/tca/commit/03d2f86aa814aa1bfa1c38b149d5d48187af459d))
* **sync:** hold a new change's first push for an undo grace window ([#112](https://github.com/hrzlgnm/tca/issues/112)) ([9fe2f48](https://github.com/hrzlgnm/tca/commit/9fe2f481b123b939b6ef1734af2e627d3a7ea04b))
* **sync:** refresh and retire server Calendars ([#113](https://github.com/hrzlgnm/tca/issues/113)) ([a0e8d72](https://github.com/hrzlgnm/tca/commit/a0e8d720b64778058ef9a2105789030ae5852fd2))
* **sync:** run background sync from the app ([#105](https://github.com/hrzlgnm/tca/issues/105)) ([4b0be01](https://github.com/hrzlgnm/tca/commit/4b0be01b7dbd048c6de0b9154f842a52f9c05593))
* **tauri:** use a separate dev app identifier for dev and manually built binaries ([#169](https://github.com/hrzlgnm/tca/issues/169)) ([6c34c76](https://github.com/hrzlgnm/tca/commit/6c34c76de07912121f887f5d25215a976e33bd8f))
* **time-entries:** read-only Time-entry lane beside each day ([#132](https://github.com/hrzlgnm/tca/issues/132)) ([7852d12](https://github.com/hrzlgnm/tca/commit/7852d1266f73a2fe6008021c5933b97a68feaa2c))
* **time-tracker:** connect a Clockodo Time tracker with email and API key ([#131](https://github.com/hrzlgnm/tca/issues/131)) ([60b2b2d](https://github.com/hrzlgnm/tca/commit/60b2b2d9ed89b9009e3aae4b25a36d7494295005))
* **time-tracker:** name tca to Clockodo by its application identifier ([#136](https://github.com/hrzlgnm/tca/issues/136)) ([0127c12](https://github.com/hrzlgnm/tca/commit/0127c127538f8a91833fce77069ef19cea9d1e4b))
* **time-tracking:** color Time entries by customer ([#198](https://github.com/hrzlgnm/tca/issues/198)) ([eb19eda](https://github.com/hrzlgnm/tca/commit/eb19eda056f5ee55932463bb4cc3ca69a2632313))
* **time-tracking:** configure customer booking preferences ([#204](https://github.com/hrzlgnm/tca/issues/204)) ([2f37e78](https://github.com/hrzlgnm/tca/commit/2f37e780ca149e8870e58cab9b1761843fae4066))
* **time-tracking:** open Clockodo booking dialogs without waiting for picker reads ([#259](https://github.com/hrzlgnm/tca/issues/259)) ([ff17e0a](https://github.com/hrzlgnm/tca/commit/ff17e0ab1ce73240a163bd834da0c9cf235ded63))
* **time-tracking:** prioritize Time entry description ([#206](https://github.com/hrzlgnm/tca/issues/206)) ([d84bffb](https://github.com/hrzlgnm/tca/commit/d84bffbbddad097887f2a70632d444832dbedb69))
* **time-tracking:** show hidden Customers when booking ([#281](https://github.com/hrzlgnm/tca/issues/281)) ([60b7a2d](https://github.com/hrzlgnm/tca/commit/60b7a2d3d283d9b443301bc47ba0c214dd9e6281))
* **time-tracking:** show saved booking preferences before Clockodo pickers load ([#291](https://github.com/hrzlgnm/tca/issues/291)) ([328b262](https://github.com/hrzlgnm/tca/commit/328b262819be500207f445bd08c6a9c23acda655))
* **time-tracking:** warm Clockodo booking choices proactively ([#266](https://github.com/hrzlgnm/tca/issues/266)) ([b9a8016](https://github.com/hrzlgnm/tca/commit/b9a80164e9b3760a54d10f60bf689d53663635cd))
* **tracking:** book an Absence in the Time tracker ([#267](https://github.com/hrzlgnm/tca/issues/267)) ([1b19289](https://github.com/hrzlgnm/tca/commit/1b19289fa19816495cde7b134f23aac594685d48))
* **tracking:** book Time entries from Events with Undo ([#148](https://github.com/hrzlgnm/tca/issues/148)) ([9130fb8](https://github.com/hrzlgnm/tca/commit/9130fb819712d638df636d4bddd88677504b45f9))
* **tracking:** c changes the Customer and e edits the fields ([#512](https://github.com/hrzlgnm/tca/issues/512)) ([720f3dd](https://github.com/hrzlgnm/tca/commit/720f3ddb40c4b9f2edd70e746f018a9d008d5d6b))
* **tracking:** let the Track dialog own the booking refusals ([#584](https://github.com/hrzlgnm/tca/issues/584)) ([cd07477](https://github.com/hrzlgnm/tca/commit/cd0747776fd23ddd3ab512421f69367d5921431b))
* **tracking:** make the entry text instantly editable and surface c for the Customer ([#527](https://github.com/hrzlgnm/tca/issues/527)) ([19561b2](https://github.com/hrzlgnm/tca/commit/19561b292fc4a40c9c48958bf01f43dcb27265ad))
* **tracking:** multiline text in Time entries ([#511](https://github.com/hrzlgnm/tca/issues/511)) ([9a28e47](https://github.com/hrzlgnm/tca/commit/9a28e47b6e3f562aaec512a76d3269f9b1fae53b))
* **tracking:** offer the Absence sick note as a Without / With dropdown ([#287](https://github.com/hrzlgnm/tca/issues/287)) ([0242ac9](https://github.com/hrzlgnm/tca/commit/0242ac9280be8392071b1904d8bbc5cc9b0c261b))
* **tracking:** preselect the only available service when booking a Time entry ([#154](https://github.com/hrzlgnm/tca/issues/154)) ([77da62e](https://github.com/hrzlgnm/tca/commit/77da62e2801630c9502304ab310861923fe52289))
* **tracking:** resolve a covering booking by deleting the entries it eats up ([#624](https://github.com/hrzlgnm/tca/issues/624)) ([f575ab8](https://github.com/hrzlgnm/tca/commit/f575ab85dcac912d3cc6bdc750374c4c943bb5ae))
* **tracking:** show nonbusiness days in the day lane ([#611](https://github.com/hrzlgnm/tca/issues/611)) ([e991a63](https://github.com/hrzlgnm/tca/commit/e991a638e058fceef1d14c264f926384773c1b12))
* **tray:** keep tca running in the tray with autostart ([#274](https://github.com/hrzlgnm/tca/issues/274)) ([20b052b](https://github.com/hrzlgnm/tca/commit/20b052bae1f2392a01252037c8ff92d2dd3a347e))
* **ui:** add the week view ([#88](https://github.com/hrzlgnm/tca/issues/88)) ([9c88a64](https://github.com/hrzlgnm/tca/commit/9c88a64dfa258af7a5a44ab42406d10db5518721))
* **ui:** distinguish error toasts from ordinary toasts ([#196](https://github.com/hrzlgnm/tca/issues/196)) ([db0a758](https://github.com/hrzlgnm/tca/commit/db0a758b6620e9c3d6f52f4d20bd4325749739b5))
* **ui:** let the Accounts popover take half the window width ([#620](https://github.com/hrzlgnm/tca/issues/620)) ([a50e74a](https://github.com/hrzlgnm/tca/commit/a50e74ac66eb2629b103880a7295d66f1508dd67))
* **ui:** open Accounts with Ctrl/Cmd+, ([#323](https://github.com/hrzlgnm/tca/issues/323)) ([2025266](https://github.com/hrzlgnm/tca/commit/2025266f1033b5fa5dfad87e5635557d35853453))
* **ui:** open config dialogs as popovers ([#187](https://github.com/hrzlgnm/tca/issues/187)) ([b926b24](https://github.com/hrzlgnm/tca/commit/b926b245bb6e0a1a7191496c4f8a5f2da6a3629b))
* **ui:** show remaining time in Undo toasts ([#188](https://github.com/hrzlgnm/tca/issues/188)) ([d6ebdcc](https://github.com/hrzlgnm/tca/commit/d6ebdccf1fb3f00612d6ce429af58debb3d2a88b))
* **ui:** update Events immediately on Undo ([#195](https://github.com/hrzlgnm/tca/issues/195)) ([e9ac966](https://github.com/hrzlgnm/tca/commit/e9ac9667c8a02e52bb4c448fd43a7a7c815463d5))
* **webview:** block external drag-and-drop and navigation away from tca ([#173](https://github.com/hrzlgnm/tca/issues/173)) ([810cbbd](https://github.com/hrzlgnm/tca/commit/810cbbd819c41d5bbb017185f1839b7ce3ee17f7))
* **week-view:** show and edit Event Categories ([#275](https://github.com/hrzlgnm/tca/issues/275)) ([5029cb7](https://github.com/hrzlgnm/tca/commit/5029cb7287e8da50454a03232d4b3c7dd5e8f537))
* **week-view:** show and edit Event descriptions ([#270](https://github.com/hrzlgnm/tca/issues/270)) ([5f81740](https://github.com/hrzlgnm/tca/commit/5f817400bf418cd204be37fdc67219f5b61f7f64))
* **week:** book Time entries without an Event ([#159](https://github.com/hrzlgnm/tca/issues/159)) ([307b254](https://github.com/hrzlgnm/tca/commit/307b254ac2b5f5ef3edb2440435ffc2859913e1f))
* **week:** draw the Event popover's Calendar choice in the app style ([#239](https://github.com/hrzlgnm/tca/issues/239)) ([c6fe79c](https://github.com/hrzlgnm/tca/commit/c6fe79c7f31f9c756598b6425547dc3fb181f6d7))
* **week:** edit, delete and drag Time entries in the lane ([#163](https://github.com/hrzlgnm/tca/issues/163)) ([672a8c1](https://github.com/hrzlgnm/tca/commit/672a8c1b368c3d9c09aa0ba87cff943cbfe54944))
* **week:** give each Event class its own mark and the read-only Calendar an eye ([#298](https://github.com/hrzlgnm/tca/issues/298)) ([45f9f7b](https://github.com/hrzlgnm/tca/commit/45f9f7b2024a2f031d9357be37929399979301f8))
* **week:** give every command palette row an MDI icon ([#547](https://github.com/hrzlgnm/tca/issues/547)) ([eb8b341](https://github.com/hrzlgnm/tca/commit/eb8b341d613355691a6fb9f34b382ed8e42e1d2b))
* **week:** give the Event popover more width ([#596](https://github.com/hrzlgnm/tca/issues/596)) ([818fcd5](https://github.com/hrzlgnm/tca/commit/818fcd5af7d091211407df020e02f1f015901e81))
* **week:** indicate the 15-minute grid ([#551](https://github.com/hrzlgnm/tca/issues/551)) ([4ccfd75](https://github.com/hrzlgnm/tca/commit/4ccfd7543bfa919aae71a7f1316f129fbdee62d6))
* **week:** keep Event and Time entry mutations immediately visible ([#241](https://github.com/hrzlgnm/tca/issues/241)) ([67a4a38](https://github.com/hrzlgnm/tca/commit/67a4a3851d7b7fbfc8568fe9730dd179cfaeef0c))
* **week:** mark Absence booking with an airplane icon ([#345](https://github.com/hrzlgnm/tca/issues/345)) ([c363d83](https://github.com/hrzlgnm/tca/commit/c363d834d2d5221d77a68605607c3c9a3a7c0e77))
* **week:** mark Time entries before the edit lock in the lane ([#334](https://github.com/hrzlgnm/tca/issues/334)) ([137cf12](https://github.com/hrzlgnm/tca/commit/137cf1244cda0a1af85de598fc08836686152c2f))
* **week:** move Book an Absence next to Commands ([#623](https://github.com/hrzlgnm/tca/issues/623)) ([ee8b6ea](https://github.com/hrzlgnm/tca/commit/ee8b6ea1940482751f6c668fbcc9f74f41e05ea1))
* **week:** option to hide the weekend ([#142](https://github.com/hrzlgnm/tca/issues/142)) ([7846d53](https://github.com/hrzlgnm/tca/commit/7846d5348daefe1ad5dea70c5140ae743e704641))
* **week:** preload the shown week's month for faster week switching ([#282](https://github.com/hrzlgnm/tca/issues/282)) ([20f27a5](https://github.com/hrzlgnm/tca/commit/20f27a53101cef3ac2bd9b9bc84fa0b0afc08344))
* **week:** preview lane drags, and lay out and label lane entries for reading ([#176](https://github.com/hrzlgnm/tca/issues/176)) ([ae6f2b4](https://github.com/hrzlgnm/tca/commit/ae6f2b44d7f9493ccc6c3884b83bdf6d34e70922))
* **week:** read and set VEVENT CLASS, marking non-public Events ([#289](https://github.com/hrzlgnm/tca/issues/289)) ([480244f](https://github.com/hrzlgnm/tca/commit/480244f24e7efa91f89588e52fcbc60148a64c80))
* **week:** rename the Time entries view to Time tracking ([#546](https://github.com/hrzlgnm/tca/issues/546)) ([6645dee](https://github.com/hrzlgnm/tca/commit/6645deea901a755d98da9002994944dedb5b36dd))
* **week:** resize Events and Time entries from either end ([#552](https://github.com/hrzlgnm/tca/issues/552)) ([1fa92ed](https://github.com/hrzlgnm/tca/commit/1fa92edb17c8b18d66bf98982843376ff57a8afc))
* **week:** resize Time entries by dragging and nudge them by keyboard ([#513](https://github.com/hrzlgnm/tca/issues/513)) ([1250de0](https://github.com/hrzlgnm/tca/commit/1250de04aea0ee1d25b733b999bc29881654f775))
* **week:** resolve an untouched weekly weekday list by scope ([#332](https://github.com/hrzlgnm/tca/issues/332)) ([f1a9cf2](https://github.com/hrzlgnm/tca/commit/f1a9cf2d65454006e2924b5802d0d4eca170e475))
* **week:** set and change an Event's repeat rule ([#309](https://github.com/hrzlgnm/tca/issues/309)) ([ca2fc93](https://github.com/hrzlgnm/tca/commit/ca2fc930374f1cba85723c5a3aa4b7b4e3470fd8))
* **week:** show a focused Time entry's selection and keys ([#516](https://github.com/hrzlgnm/tca/issues/516)) ([e314717](https://github.com/hrzlgnm/tca/commit/e314717447f4596d2a28d9d5e72511f2e797e9d3))
* **week:** show a loading indicator while the week loads ([#303](https://github.com/hrzlgnm/tca/issues/303)) ([aa16ba7](https://github.com/hrzlgnm/tca/commit/aa16ba772fe2730806e09a7c8e3535ccfc22c212))
* **week:** show Alt+arrow moves and resizes immediately ([#255](https://github.com/hrzlgnm/tca/issues/255)) ([e628144](https://github.com/hrzlgnm/tca/commit/e62814453ece30175539ae33803fa8a0e62d4678))
* **week:** show an Event as busy or free ([#589](https://github.com/hrzlgnm/tca/issues/589)) ([873b9d1](https://github.com/hrzlgnm/tca/commit/873b9d16905a2c35888dc95646a3cb308867ac0a))
* **week:** show full-width resize handles at rest ([#625](https://github.com/hrzlgnm/tca/issues/625)) ([47e3e51](https://github.com/hrzlgnm/tca/commit/47e3e51c959889d2b6e9123e52b165a909019b73))
* **week:** show new Time entries immediately and undo them ([#211](https://github.com/hrzlgnm/tca/issues/211)) ([b886305](https://github.com/hrzlgnm/tca/commit/b886305720b09827cb6b13ee91a994ef5586f9ca))
* **week:** show no planned time in any view ([#583](https://github.com/hrzlgnm/tca/issues/583)) ([f1bd71f](https://github.com/hrzlgnm/tca/commit/f1bd71f879fa424878faf55507a4452ec0bc1d9f))
* **week:** show per-source sync activity and estimated progress ([#355](https://github.com/hrzlgnm/tca/issues/355)) ([1985655](https://github.com/hrzlgnm/tca/commit/1985655ce597613c8b94ec18f8590a5d317b6e4e))
* **week:** show the week's booked hours against target hours ([#619](https://github.com/hrzlgnm/tca/issues/619)) ([267b0e7](https://github.com/hrzlgnm/tca/commit/267b0e7f20159d5f288d403981c1fe74cec29c1d))
* **week:** show tracked time only in the Time tracking view ([#578](https://github.com/hrzlgnm/tca/issues/578)) ([5ee535c](https://github.com/hrzlgnm/tca/commit/5ee535cbf34d10ba3674ab121aa40bb774de345e))
* **week:** stack Time entry card lines and mark billable by symbol ([#240](https://github.com/hrzlgnm/tca/issues/240)) ([215613f](https://github.com/hrzlgnm/tca/commit/215613f84540681d76d91e7eb5ce43e93da1626b))
* **week:** start the week on the locale's first day, configurable ([#139](https://github.com/hrzlgnm/tca/issues/139)) ([0be246a](https://github.com/hrzlgnm/tca/commit/0be246a92f093049777a8db1b0535ff7c31091bc))
* **week:** stop marking Events as tracked ([#582](https://github.com/hrzlgnm/tca/issues/582)) ([5285efd](https://github.com/hrzlgnm/tca/commit/5285efd01df2132333a82185721e3de89ec21f74))
* **week:** switch between Calendar, Calendar + Time entries and Time entries views ([#175](https://github.com/hrzlgnm/tca/issues/175)) ([cd4618e](https://github.com/hrzlgnm/tca/commit/cd4618e7781b7f8b968beeeb96cc1d8496901e50))
* **week:** use 15-minute increments in time pickers ([#244](https://github.com/hrzlgnm/tca/issues/244)) ([6fcf226](https://github.com/hrzlgnm/tca/commit/6fcf2264ae662f8d9b5dd578142530af9617cb17))


### Bug Fixes

* **accounts:** drop the setup screen's button box from colour swatches ([#545](https://github.com/hrzlgnm/tca/issues/545)) ([4d9e1af](https://github.com/hrzlgnm/tca/commit/4d9e1af711e324ef26a57f84a8055c1c72355705))
* **editing:** allow moving an Event back before its first move settles ([#245](https://github.com/hrzlgnm/tca/issues/245)) ([4424a90](https://github.com/hrzlgnm/tca/commit/4424a90a37b7c8d412a17597a2b2561871df11d7))
* **events:** address CodeAnt's review of [#103](https://github.com/hrzlgnm/tca/issues/103) ([#106](https://github.com/hrzlgnm/tca/issues/106)) ([1b6a987](https://github.com/hrzlgnm/tca/commit/1b6a987ed3fadbb0bea2af60d30fb5449fbff6e4))
* **invitations:** force a resend when Retrying a stored Reply ([#292](https://github.com/hrzlgnm/tca/issues/292)) ([5a8c324](https://github.com/hrzlgnm/tca/commit/5a8c3241203e77126ba9edc12cd44676b4ddb02e))
* **invitations:** let any meeting be deleted whole from my own Calendar ([#636](https://github.com/hrzlgnm/tca/issues/636)) ([02eb331](https://github.com/hrzlgnm/tca/commit/02eb331ab36464d5aa7123bb9c3c02973d49654a))
* **invitations:** never suggest an attendee name with garbled characters ([#598](https://github.com/hrzlgnm/tca/issues/598)) ([dc4df7e](https://github.com/hrzlgnm/tca/commit/dc4df7e2d9684c295082cea726d6472728de99b4))
* **palette:** avoid adding an Event prefix to new titles ([#231](https://github.com/hrzlgnm/tca/issues/231)) ([767b4e3](https://github.com/hrzlgnm/tca/commit/767b4e3241be6ad72d9f1e4a4a557814a2e54daa))
* **palette:** keep the command palette usable when its input loses focus ([#262](https://github.com/hrzlgnm/tca/issues/262)) ([996ef3d](https://github.com/hrzlgnm/tca/commit/996ef3d0e04d43dfa4801f2bf6d574995bd808e8))
* **pending:** delete the unreachable Split-tail branch and test the real one ([#528](https://github.com/hrzlgnm/tca/issues/528)) ([a3e87ae](https://github.com/hrzlgnm/tca/commit/a3e87aea4872ca48a3a693e0948168056d297d37))
* **reminders:** a hidden Calendar still reminds ([#369](https://github.com/hrzlgnm/tca/issues/369)) ([9dcb5e1](https://github.com/hrzlgnm/tca/commit/9dcb5e12006fb4392b7eac00c4ae98363c437d2c))
* **reminders:** fire no Reminder for a hidden Override ([#340](https://github.com/hrzlgnm/tca/issues/340)) ([bbbaf05](https://github.com/hrzlgnm/tca/commit/bbbaf050cfea45045e47df56bdcd199e44c63e77))
* **reminders:** list a summary's Reminders, and remind once per Event across Calendars ([#373](https://github.com/hrzlgnm/tca/issues/373)) ([833a4b5](https://github.com/hrzlgnm/tca/commit/833a4b5fc8419ffb9688c668f5a405798ef6ef0b))
* **reminders:** list recently shown Reminders after a restart ([#376](https://github.com/hrzlgnm/tca/issues/376)) ([1e8a9a4](https://github.com/hrzlgnm/tca/commit/1e8a9a4ea91c392a8e3996878aade32ced2ca498))
* **reminders:** log a projection read error instead of collapsing it ([#482](https://github.com/hrzlgnm/tca/issues/482)) ([0d0dcd0](https://github.com/hrzlgnm/tca/commit/0d0dcd0326e87e228fdbd43878fcbee3f3d8310b))
* **reminders:** name a timed Occurrence at midnight as a date-time ([#542](https://github.com/hrzlgnm/tca/issues/542)) ([097d8c0](https://github.com/hrzlgnm/tca/commit/097d8c0ccb3fca9a396adf54ebaa93736fda23d2))
* **reminders:** name a UTC Series Reminder's Occurrence with its Z ([#544](https://github.com/hrzlgnm/tca/issues/544)) ([4649ca0](https://github.com/hrzlgnm/tca/commit/4649ca094ff77d0df4eed0918ef2c2f15f6d95c9))
* **reminders:** open meetings in the browser and copy their links from Rust ([#640](https://github.com/hrzlgnm/tca/issues/640)) ([12cae9a](https://github.com/hrzlgnm/tca/commit/12cae9a62ad5ce80165834b7ec664225d463b178))
* **reminders:** recognize meeting links wherever an Event carries them ([#638](https://github.com/hrzlgnm/tca/issues/638)) ([f3f5f91](https://github.com/hrzlgnm/tca/commit/f3f5f91058903ad919b71eb0a277ff1881110c74))
* **reminders:** record a Reminder as shown before its notification shows ([#379](https://github.com/hrzlgnm/tca/issues/379)) ([e08b7c5](https://github.com/hrzlgnm/tca/commit/e08b7c5206b74cf4fc475ec7a3b7516e066299e4))
* **spell:** keep the chosen suggestion and case model replacements ([#325](https://github.com/hrzlgnm/tca/issues/325)) ([503782d](https://github.com/hrzlgnm/tca/commit/503782d1044ef56998ff7a408500bb5b00832ac1))
* **spell:** keep underlines on their words after a line break ([#571](https://github.com/hrzlgnm/tca/issues/571)) ([0080e69](https://github.com/hrzlgnm/tca/commit/0080e69d769018845e2ae8a5068eb14e46e5b5a9))
* **spell:** quote the text to replace instead of counting indices ([#509](https://github.com/hrzlgnm/tca/issues/509)) ([16473be](https://github.com/hrzlgnm/tca/commit/16473be305014fac59697eb84dc513a634d05335))
* **store:** never reuse Account and Calendar ids ([#87](https://github.com/hrzlgnm/tca/issues/87)) ([c1434df](https://github.com/hrzlgnm/tca/commit/c1434df21d11d4189765011324add0119e5c09ce))
* **store:** vacuum the database after an Account is removed ([#621](https://github.com/hrzlgnm/tca/issues/621)) ([ff58066](https://github.com/hrzlgnm/tca/commit/ff58066b4532e7e2a120c4419e2bf94cd91304e0))
* **sync:** a Calendar Disabled during its sync stores and sends nothing more ([#377](https://github.com/hrzlgnm/tca/issues/377)) ([6d3415b](https://github.com/hrzlgnm/tca/commit/6d3415b23f34fddb7000f862956547eeba04bed4))
* **sync:** base an unconfirmed retry's backoff on the stored attempt count ([#236](https://github.com/hrzlgnm/tca/issues/236)) ([abe2457](https://github.com/hrzlgnm/tca/commit/abe2457cd35d3855ba037b2285991a78d23a94fd))
* **sync:** keep the answered Invitation's UID through a Reply's replay ([#299](https://github.com/hrzlgnm/tca/issues/299)) ([50c64e5](https://github.com/hrzlgnm/tca/commit/50c64e59315976eef9af2571885dd290a444fdcc))
* **sync:** refuse undo for a push claim left by a crashed run ([#119](https://github.com/hrzlgnm/tca/issues/119)) ([f465209](https://github.com/hrzlgnm/tca/commit/f465209bcf70904df05de8a610c45a2415397777))
* **sync:** refuse undo while a push has the change in flight ([#91](https://github.com/hrzlgnm/tca/issues/91)) ([0613676](https://github.com/hrzlgnm/tca/commit/0613676a9b6745ce1cd5ddff25fcd6d92e18ce13))
* **sync:** replay outcomes missed by the week view ([#178](https://github.com/hrzlgnm/tca/issues/178)) ([7c53bca](https://github.com/hrzlgnm/tca/commit/7c53bcad558824f0fbb1497b1e9fb3db7de5095a))
* **sync:** serialize overlapping sync runs per Calendar ([#92](https://github.com/hrzlgnm/tca/issues/92)) ([e222e34](https://github.com/hrzlgnm/tca/commit/e222e34fc413a7b72565043914c9d3213cbd8725))
* **tracking:** a half-day Absence blocks no work booking ([#617](https://github.com/hrzlgnm/tca/issues/617)) ([70fff12](https://github.com/hrzlgnm/tca/commit/70fff12658e9d483d8d5a2fb2ce986a4042f5a2c))
* **tracking:** check Absences for the submitted booking span ([#300](https://github.com/hrzlgnm/tca/issues/300)) ([d064f1c](https://github.com/hrzlgnm/tca/commit/d064f1c1130716f247451567cef6f6128432ff18))
* **tracking:** keep a Time entry attached when a Primary's recurrence identity changes ([#329](https://github.com/hrzlgnm/tca/issues/329)) ([5e6603a](https://github.com/hrzlgnm/tca/commit/5e6603a2d0ae9e61d3047e538964b2b39ab72c39))
* **tracking:** keep a Track dialog open when another entry's deletion is confirmed ([#599](https://github.com/hrzlgnm/tca/issues/599)) ([fe1c6fa](https://github.com/hrzlgnm/tca/commit/fe1c6faf82a21f71c75e4ca545c6aa8cc53a489a))
* **tracking:** reject stale Time entry edits ([#181](https://github.com/hrzlgnm/tca/issues/181)) ([990b001](https://github.com/hrzlgnm/tca/commit/990b0014eb56b9a73eabcd7bbd31112df47b6cc2))
* **tracking:** write a Clockodo refresh's cache updates in one transaction ([#351](https://github.com/hrzlgnm/tca/issues/351)) ([76b8336](https://github.com/hrzlgnm/tca/commit/76b8336d6aec8d4e199357c20c1c9c4134659598))
* **tray:** drop the " tca" suffix from the systray menu labels ([#322](https://github.com/hrzlgnm/tca/issues/322)) ([7ada419](https://github.com/hrzlgnm/tca/commit/7ada419d2d9c88470c99aab0b2b851a7cae74ad0))
* **ui:** clarify the add-calendar prompt ([#191](https://github.com/hrzlgnm/tca/issues/191)) ([660b57d](https://github.com/hrzlgnm/tca/commit/660b57d003218643cc511b889d9224c9748fa5b5))
* **ui:** honor reduced motion in CSS transitions ([#115](https://github.com/hrzlgnm/tca/issues/115)) ([f807634](https://github.com/hrzlgnm/tca/commit/f807634de76a54aa4aac2153df30916a6bead8e0))
* **ui:** indicate account loading ([#192](https://github.com/hrzlgnm/tca/issues/192)) ([393f7e5](https://github.com/hrzlgnm/tca/commit/393f7e5acf3d9caa446dddab4264b65076c4a37f))
* **ui:** open week picker from command palette ([#197](https://github.com/hrzlgnm/tca/issues/197)) ([70de45e](https://github.com/hrzlgnm/tca/commit/70de45e155e7b96d6763e1f581dd5547dce855c1))
* **ui:** show account loading at startup ([#194](https://github.com/hrzlgnm/tca/issues/194)) ([0b2fcd9](https://github.com/hrzlgnm/tca/commit/0b2fcd9f33a6beb1ca79e673a3f05b36c56c3342))
* **ui:** use --muted for identifying field borders ([#348](https://github.com/hrzlgnm/tca/issues/348)) ([a4cc684](https://github.com/hrzlgnm/tca/commit/a4cc684c2b9df74f0b9b115483195e7032b68bb1))
* **week-view:** remove the redundant r rename shortcut ([#269](https://github.com/hrzlgnm/tca/issues/269)) ([06b1e93](https://github.com/hrzlgnm/tca/commit/06b1e93f5bf73a0d4c1d4d2dc515a3de9f1bcc02))
* **week:** arrow keys in the mini-month and focus after picking ([#260](https://github.com/hrzlgnm/tca/issues/260)) ([63e11a5](https://github.com/hrzlgnm/tca/commit/63e11a52352ea30b21916d4778effbc4f0f6a228))
* **week:** chain quick keyboard moves and keep them drawn until they land ([#526](https://github.com/hrzlgnm/tca/issues/526)) ([41b6a3a](https://github.com/hrzlgnm/tca/commit/41b6a3aedc6dfafa437cb9d215c4b2756fec8f01))
* **week:** disable the day-header Absence button before the edit lock ([#365](https://github.com/hrzlgnm/tca/issues/365)) ([34032f6](https://github.com/hrzlgnm/tca/commit/34032f65302192c06ff6e4549541b05ca75b9650))
* **week:** draw no Absence in Calendar-only view ([#326](https://github.com/hrzlgnm/tca/issues/326)) ([db3e17c](https://github.com/hrzlgnm/tca/commit/db3e17c476e3b1afd1be8449879f55c3f67aab51))
* **week:** drop text selection left by drags ([#250](https://github.com/hrzlgnm/tca/issues/250)) ([e11ee6d](https://github.com/hrzlgnm/tca/commit/e11ee6dfe708418d3f0e02f866c8de03d1e45a86))
* **week:** drop the airplane from the Absence palette row ([#349](https://github.com/hrzlgnm/tca/issues/349)) ([a1def74](https://github.com/hrzlgnm/tca/commit/a1def74ec90f8f32d6e19fcc396e44d5a3244d3d))
* **week:** honor reduced motion in the week view's transitions ([#114](https://github.com/hrzlgnm/tca/issues/114)) ([9e23210](https://github.com/hrzlgnm/tca/commit/9e232102e1127bde3a19b9f9da44c561e37ec4ab))
* **week:** keep a popover still when its own fields scroll ([#321](https://github.com/hrzlgnm/tca/issues/321)) ([6660305](https://github.com/hrzlgnm/tca/commit/666030544d6edda56183f8ddd68ce40847723766))
* **week:** let one range entry confirm only one booking projection ([#525](https://github.com/hrzlgnm/tca/issues/525)) ([ffd8933](https://github.com/hrzlgnm/tca/commit/ffd89336d8be916e896fc26bc3cfc826d7b3015a))
* **week:** make the half and quarter-hour grid lines visible ([#626](https://github.com/hrzlgnm/tca/issues/626)) ([b8cfaaa](https://github.com/hrzlgnm/tca/commit/b8cfaaaf672ed3402295cdd1f311b033d23b8cbf))
* **week:** route edit and delete to a retained Override's own component ([#327](https://github.com/hrzlgnm/tca/issues/327)) ([f430374](https://github.com/hrzlgnm/tca/commit/f4303740767b5cc0877e0ced42ff88e53a233f92))
* **week:** say "Updated" after editing or moving a Time entry ([#230](https://github.com/hrzlgnm/tca/issues/230)) ([0556ff7](https://github.com/hrzlgnm/tca/commit/0556ff7cc2747a5bc364fd13c787268087043673))
* **week:** select a Time entry on click and give focus back ([#517](https://github.com/hrzlgnm/tca/issues/517)) ([190c29a](https://github.com/hrzlgnm/tca/commit/190c29a4a64847d2ab14f0540047db4ce2423016))
* **week:** show the Syncing indicator next to the Commands button ([#118](https://github.com/hrzlgnm/tca/issues/118)) ([09cdddb](https://github.com/hrzlgnm/tca/commit/09cdddb0736a164c3028995728964f59904a54d3))
* **week:** style Add custom and Retry buttons as app pills ([#317](https://github.com/hrzlgnm/tca/issues/317)) ([f0121d4](https://github.com/hrzlgnm/tca/commit/f0121d447aac767e2b977f40935397630e9941f9))
* **week:** use --muted for the pill border to meet 3:1 contrast ([#346](https://github.com/hrzlgnm/tca/issues/346)) ([34b5cd8](https://github.com/hrzlgnm/tca/commit/34b5cd856bd60f772f8ab49aace3db876f11dadf))
* **week:** use the app's listbox for Class and Category choices ([#293](https://github.com/hrzlgnm/tca/issues/293)) ([e53b8a4](https://github.com/hrzlgnm/tca/commit/e53b8a4030ae3df54684f584b7712be98a62f490))


### Performance Improvements

* **core:** index Event search spans so range reads skip resources ([#302](https://github.com/hrzlgnm/tca/issues/302)) ([e92a5f9](https://github.com/hrzlgnm/tca/commit/e92a5f91f8c915aa53a31e13ab50316b3335e15f))
* **reminders:** finish the Reminder projection ([#336](https://github.com/hrzlgnm/tca/issues/336)) ([3c7db33](https://github.com/hrzlgnm/tca/commit/3c7db33b12ff08ef945a2054d7f02e35ae175ddf))
* **reminders:** materialise Reminder firings for indexed resolution ([#304](https://github.com/hrzlgnm/tca/issues/304)) ([3e4e0c1](https://github.com/hrzlgnm/tca/commit/3e4e0c14ecaab445e58faf60eb417df174ea1042))
* **reminders:** read the startup catch-up from the projection ([#356](https://github.com/hrzlgnm/tca/issues/356)) ([303881e](https://github.com/hrzlgnm/tca/commit/303881e532295247ad35fb1e72a21736c3ed6615))
* **startup:** plan Reminders off the store lock and expand Events in parallel ([#263](https://github.com/hrzlgnm/tca/issues/263)) ([2a5f44c](https://github.com/hrzlgnm/tca/commit/2a5f44c014eebf7fbe1080aa396f3cdc0012732c))
* **sync:** queue an Account once when a move touches two of its Calendars ([#235](https://github.com/hrzlgnm/tca/issues/235)) ([f9d75a9](https://github.com/hrzlgnm/tca/commit/f9d75a91878a25fbb4a70bdb2ebd2df497fdbd89))


### Reverts

* "feat(events): create, view and edit Events from a popover ([#95](https://github.com/hrzlgnm/tca/issues/95))" ([#101](https://github.com/hrzlgnm/tca/issues/101)) ([d634c88](https://github.com/hrzlgnm/tca/commit/d634c88de0bbe0c903d342b16e36cbed82c620f5))


### Dependencies

* lock file maintenance ([#490](https://github.com/hrzlgnm/tca/issues/490)) ([5789302](https://github.com/hrzlgnm/tca/commit/578930246c6c7d26a858676b483e0d04c5594de3))
* lock file maintenance ([#633](https://github.com/hrzlgnm/tca/issues/633)) ([855b021](https://github.com/hrzlgnm/tca/commit/855b021e5853b61a357861976ee4372fca636ae1))
* lock file maintenance ([#66](https://github.com/hrzlgnm/tca/issues/66)) ([8337bf4](https://github.com/hrzlgnm/tca/commit/8337bf4348357c0a53c97c9afb25faa233390687))
* lock file maintenance ([#77](https://github.com/hrzlgnm/tca/issues/77)) ([d5b740b](https://github.com/hrzlgnm/tca/commit/d5b740ba10bc633f02d162c37562802574984946))
* pin dependencies ([#53](https://github.com/hrzlgnm/tca/issues/53)) ([2411572](https://github.com/hrzlgnm/tca/commit/24115727baea48fde2f53b5ab4aaa67e0a1f5737))
* pin dependency @types/nspell to 2.1.6 ([#324](https://github.com/hrzlgnm/tca/issues/324)) ([0c6a107](https://github.com/hrzlgnm/tca/commit/0c6a10732ef422fb70e0c78d093f844b4aa47f29))
* update dependency @tauri-apps/cli to v2.13.1 ([#59](https://github.com/hrzlgnm/tca/issues/59)) ([ca40a88](https://github.com/hrzlgnm/tca/commit/ca40a88b20c1bc2b368da1a6ba0affcdc3f52bd0))
* update dependency jsdom to v31.3.0 ([#180](https://github.com/hrzlgnm/tca/issues/180)) ([4aedb2a](https://github.com/hrzlgnm/tca/commit/4aedb2a58482b88ae58f8d221c837b862a255dba))
* update dependency prettier to v3.10.3 ([#252](https://github.com/hrzlgnm/tca/issues/252)) ([ad624b8](https://github.com/hrzlgnm/tca/commit/ad624b890ff0882f3cb2d028bc91088185da4e13))
* update dependency python to 3.15 ([#108](https://github.com/hrzlgnm/tca/issues/108)) ([404e696](https://github.com/hrzlgnm/tca/commit/404e696820a4957853948e7f483755db2c42ad3e))
* update dependency svelte to v5.61.0 ([#172](https://github.com/hrzlgnm/tca/issues/172)) ([aa57d52](https://github.com/hrzlgnm/tca/commit/aa57d52607d6b729cf951b44ce7c4f8b75e6fc40))
* update dependency svelte to v5.61.1 ([#286](https://github.com/hrzlgnm/tca/issues/286)) ([92eff08](https://github.com/hrzlgnm/tca/commit/92eff08df6047fe0cfd070e7c7b78d06ee77b36d))
* update dependency svelte to v5.62.0 ([#572](https://github.com/hrzlgnm/tca/issues/572)) ([f0f830c](https://github.com/hrzlgnm/tca/commit/f0f830cc193944a52dc1004a9f6225dcc400b190))
* update dependency svelte to v5.63.0 ([#610](https://github.com/hrzlgnm/tca/issues/610)) ([267adad](https://github.com/hrzlgnm/tca/commit/267adad7a924ca64a76540af0fec2eaa0163fc8d))
* update dependency svelte-check to v4.8.1 ([#295](https://github.com/hrzlgnm/tca/issues/295)) ([6d1a9b4](https://github.com/hrzlgnm/tca/commit/6d1a9b497b4fb66faa805a6c2bb74dfaa1c045a0))
* update dependency ubuntu to v26 ([#65](https://github.com/hrzlgnm/tca/issues/65)) ([4384c67](https://github.com/hrzlgnm/tca/commit/4384c67375d949f958f99b5e25760b630dbfece2))
* update dependency vite to v8.4.3 ([#256](https://github.com/hrzlgnm/tca/issues/256)) ([990df37](https://github.com/hrzlgnm/tca/commit/990df3783584bb3aab9ed78406e1547f9841422a))
* update dependency vite to v8.4.4 ([#301](https://github.com/hrzlgnm/tca/issues/301)) ([0bbc68f](https://github.com/hrzlgnm/tca/commit/0bbc68f688257f711a15b59d39d920e9251e527e))
* update dtolnay/rust-toolchain digest to e3de266 ([#54](https://github.com/hrzlgnm/tca/issues/54)) ([6e5e65a](https://github.com/hrzlgnm/tca/commit/6e5e65a57ac49ec671399686a4448089b7c3308c))
* update ghcr.io/hrzlgnm/mdns-browser-ubuntu-builder:v1 docker digest to 68c494a ([#143](https://github.com/hrzlgnm/tca/issues/143)) ([834593d](https://github.com/hrzlgnm/tca/commit/834593d90e3fe6a2708eda1a8c8f5183c344d803))
* update googleapis/release-please-action digest to 27f1e90 ([#319](https://github.com/hrzlgnm/tca/issues/319)) ([25a0e11](https://github.com/hrzlgnm/tca/commit/25a0e11535441e4ae235ad7a7b04295ada44521f))
* update googleapis/release-please-action digest to 551209b ([#82](https://github.com/hrzlgnm/tca/issues/82)) ([de49d11](https://github.com/hrzlgnm/tca/commit/de49d11b559ae5abcae965a7cde5ee8abec26ef1))
* update googleapis/release-please-action digest to 668c1de ([#58](https://github.com/hrzlgnm/tca/issues/58)) ([388a23a](https://github.com/hrzlgnm/tca/commit/388a23a64c765a21dae8a0aa2b006949148d7456))
* update pnpm to v12.29.0 ([#64](https://github.com/hrzlgnm/tca/issues/64)) ([2ad3641](https://github.com/hrzlgnm/tca/commit/2ad3641b197ce11a2c005abdd782136afea58ed6))
* update pnpm to v12.30.0 ([#364](https://github.com/hrzlgnm/tca/issues/364)) ([320403c](https://github.com/hrzlgnm/tca/commit/320403cd716ced82bc4463ed9dedd027109b029c))
* update pnpm to v12.30.1 ([#372](https://github.com/hrzlgnm/tca/issues/372)) ([5ab2d61](https://github.com/hrzlgnm/tca/commit/5ab2d611e8ab7fbc16abbb2521db23121d183312))


### Documentation

* add agent git workflow from mex ([#61](https://github.com/hrzlgnm/tca/issues/61)) ([898d342](https://github.com/hrzlgnm/tca/commit/898d34271d94cda8f49cd37df70b259213b890c8))
* **adr:** record dictionary-first spell-check design ([#152](https://github.com/hrzlgnm/tca/issues/152)) ([509b8ac](https://github.com/hrzlgnm/tca/commit/509b8ac50b328c2bf18f732a0afcc7c76ade20c0))
* **adr:** record the baseline Store schema and its append-only rule ([#630](https://github.com/hrzlgnm/tca/issues/630)) ([009674e](https://github.com/hrzlgnm/tca/commit/009674e8e25aed1d3df8b55d945ec90855364c3d))
* **adr:** require WCAG AA text contrast ([#306](https://github.com/hrzlgnm/tca/issues/306)) ([454b433](https://github.com/hrzlgnm/tca/commit/454b4334d749e23a5c9825e4e6524a1fea0e9704))
* **adr:** supersede the error clause of ADR 0007 ([#505](https://github.com/hrzlgnm/tca/issues/505)) ([8ed9386](https://github.com/hrzlgnm/tca/commit/8ed9386a353c3bbc4116c6260eb1144cef12b6cc))
* **agents:** claim issues by assignee so parallel agents don't collide ([#151](https://github.com/hrzlgnm/tca/issues/151)) ([4c8184d](https://github.com/hrzlgnm/tca/commit/4c8184d91b04bc7eb6ae7f41a3aedea810c62a21))
* **agents:** document stacked PRs with gh stack ([#96](https://github.com/hrzlgnm/tca/issues/96)) ([aa2f301](https://github.com/hrzlgnm/tca/commit/aa2f3017fa50896134707f8a1774df4eb9f44a9d))
* **agents:** open PRs ready for review, never as drafts ([#71](https://github.com/hrzlgnm/tca/issues/71)) ([a32a48e](https://github.com/hrzlgnm/tca/commit/a32a48e1dac3683aca4d52e574dba2d423cfa640))
* **coffee-break:** record Coffee break and Absence automation model ([#160](https://github.com/hrzlgnm/tca/issues/160)) ([357b9e7](https://github.com/hrzlgnm/tca/commit/357b9e7f4f6cd9c2f854be3fd48bd142f93d5ac2))
* define the tracking vocabulary for Category-based mappings ([#405](https://github.com/hrzlgnm/tca/issues/405)) ([9134917](https://github.com/hrzlgnm/tca/commit/91349178551ed87067e2f7ac8864a25d7595093c))
* describe the clocko:do connection in the README ([#632](https://github.com/hrzlgnm/tca/issues/632)) ([f9fdcc0](https://github.com/hrzlgnm/tca/commit/f9fdcc0abbaf6c9d3a298cfcc2735db1e23d88b9))
* drop product mentions from README and add development warning ([#403](https://github.com/hrzlgnm/tca/issues/403)) ([1191eb6](https://github.com/hrzlgnm/tca/commit/1191eb6d6801bdff4f53d7d872e536cfa7d6cb70))
* note that gh stack sync can report success without pushing ([#515](https://github.com/hrzlgnm/tca/issues/515)) ([5d6c7fa](https://github.com/hrzlgnm/tca/commit/5d6c7fa552318b0aaf08a4248b77d589628aed18))
* record core reminder planning in an ADR ([#484](https://github.com/hrzlgnm/tca/issues/484)) ([2eefac6](https://github.com/hrzlgnm/tca/commit/2eefac6c85655310688df20e06b61967c071df5e))
* record Disabled Calendars and Display names ([#156](https://github.com/hrzlgnm/tca/issues/156)) ([5749a9d](https://github.com/hrzlgnm/tca/commit/5749a9d5f14e9d54f54851d1fbdf0b8152ffcaf8))
* record the Calendar and Time tracking domain separation ([#570](https://github.com/hrzlgnm/tca/issues/570)) ([0540b84](https://github.com/hrzlgnm/tca/commit/0540b84afa52d069df0a7742fdf5f19edebfc4fd))
* record the GNOME Online Accounts decision ([#363](https://github.com/hrzlgnm/tca/issues/363)) ([9c5537b](https://github.com/hrzlgnm/tca/commit/9c5537b14ab206db7823efa12a585477d5cb0da9))
* require CI's exact clippy command for Rust changes ([#125](https://github.com/hrzlgnm/tca/issues/125)) ([b805f95](https://github.com/hrzlgnm/tca/commit/b805f9590eb19c87eba6d24248b41464a55daaf0))
* require formatting frontend changes before pushing ([#121](https://github.com/hrzlgnm/tca/issues/121)) ([aa96605](https://github.com/hrzlgnm/tca/commit/aa966058aa5290d92f47b6886abfcb3c7b643805))
* **research:** Clockodo absence types by user rights ([#150](https://github.com/hrzlgnm/tca/issues/150)) ([b1ead51](https://github.com/hrzlgnm/tca/commit/b1ead51b1e5ca1f776dfc94d138a70f9f4879d83))
* **spell:** say why the known-word folds differ ([#461](https://github.com/hrzlgnm/tca/issues/461)) ([ab63f37](https://github.com/hrzlgnm/tca/commit/ab63f37d98b160f9512f4e1de181f6ed67c0d4dc))
* tell agents the core tests need the Radicale rig ([#330](https://github.com/hrzlgnm/tca/issues/330)) ([27c3df2](https://github.com/hrzlgnm/tca/commit/27c3df2b365269b63442e1fd2e9b0548524fc906))
* **ui:** require app-styled form controls ([#294](https://github.com/hrzlgnm/tca/issues/294)) ([5b689df](https://github.com/hrzlgnm/tca/commit/5b689df94df3b2b6856c54bcb460f362e71832b9))
* warn Clockodo Clock users that tca is not for them ([#149](https://github.com/hrzlgnm/tca/issues/149)) ([f0427a5](https://github.com/hrzlgnm/tca/commit/f0427a5efbbafd60f595bfeca4ad9f21563139d5))
* **webview:** never enable webview devtools ([#166](https://github.com/hrzlgnm/tca/issues/166)) ([de23096](https://github.com/hrzlgnm/tca/commit/de23096d94a88360bdbb00ce4a3ac19fd65c7927))


### Styles

* **prettier:** exclude release-please-managed JSON files ([#135](https://github.com/hrzlgnm/tca/issues/135)) ([9726a5f](https://github.com/hrzlgnm/tca/commit/9726a5f34d293f191962e48d7e59e5abb692c16b))


### Miscellaneous Chores

* add the MIT license and SPDX headers, checked in CI ([#73](https://github.com/hrzlgnm/tca/issues/73)) ([bb37bfd](https://github.com/hrzlgnm/tca/commit/bb37bfd5236acce588abcab0a8722eafb4cfaa9b))


### Code Refactoring

* **accounts:** extract Account access and settle the remaining state ([#533](https://github.com/hrzlgnm/tca/issues/533)) ([237c63b](https://github.com/hrzlgnm/tca/commit/237c63bfe5a1552a6e940b948aa48fe153995887))
* **accounts:** extract the Calendars feature ([#530](https://github.com/hrzlgnm/tca/issues/530)) ([286ef70](https://github.com/hrzlgnm/tca/commit/286ef70ccf74ddcaad101672d975287f616b8e90))
* **accounts:** extract the Categories feature ([#531](https://github.com/hrzlgnm/tca/issues/531)) ([2ef3712](https://github.com/hrzlgnm/tca/commit/2ef37123b5fc738524e7ab1a5dc2561dda6fd70e))
* **accounts:** extract the Known words feature ([#532](https://github.com/hrzlgnm/tca/issues/532)) ([aa96617](https://github.com/hrzlgnm/tca/commit/aa9661745b59cc1820136cf2b64cc33c7c254676))
* **accounts:** one pending protocol, Subscriptions first ([#529](https://github.com/hrzlgnm/tca/issues/529)) ([d67e0a0](https://github.com/hrzlgnm/tca/commit/d67e0a058ec8045e5c21d8e7afc20930378adcc5))
* **accounts:** rename Account label to email_address ([#251](https://github.com/hrzlgnm/tca/issues/251)) ([8a67749](https://github.com/hrzlgnm/tca/commit/8a677496f7e6586afe5f0db2f9e44ac4a94693ca))
* **api:** one TS error union and one parser ([#503](https://github.com/hrzlgnm/tca/issues/503)) ([47068f6](https://github.com/hrzlgnm/tca/commit/47068f60d76abc8fb517801529a33618213a9b5a))
* **clockodo:** one guard for login-bound answers ([#491](https://github.com/hrzlgnm/tca/issues/491)) ([80d0d32](https://github.com/hrzlgnm/tca/commit/80d0d322bda8cd7497d816619df26c9172b06a9e))
* **contract:** build Occurrence and Calendar views in one module ([#468](https://github.com/hrzlgnm/tca/issues/468)) ([35e76c5](https://github.com/hrzlgnm/tca/commit/35e76c5ee51cc36a2d1a92da0addeadbb6d0bb50))
* **contract:** expand week-view Events serially ([#338](https://github.com/hrzlgnm/tca/issues/338)) ([1555831](https://github.com/hrzlgnm/tca/commit/1555831bc6bf15a42f8559edae3ad76fde691874))
* **contract:** move event editing into an editing module ([#469](https://github.com/hrzlgnm/tca/issues/469)) ([fb59f79](https://github.com/hrzlgnm/tca/commit/fb59f791d7bb1c25ead67a47bee9b34208acb7cf))
* **contract:** move import out of the contract ([#470](https://github.com/hrzlgnm/tca/issues/470)) ([2e4fae8](https://github.com/hrzlgnm/tca/commit/2e4fae8e4b107f410d0fbac6e8c35fe55f8546ef))
* **contract:** move preferences out of the contract ([#471](https://github.com/hrzlgnm/tca/issues/471)) ([5457293](https://github.com/hrzlgnm/tca/commit/5457293ff4dfe82061f59d47af54e1cc803e3bad))
* **contract:** one closed error union for the core commands ([#501](https://github.com/hrzlgnm/tca/issues/501)) ([c66e30c](https://github.com/hrzlgnm/tca/commit/c66e30c69529963efe93473b97a98b8883edd46b))
* **contract:** read Calendar and Time tracking ranges separately ([#581](https://github.com/hrzlgnm/tca/issues/581)) ([d34f869](https://github.com/hrzlgnm/tca/commit/d34f8697470b396482d53bf46003b401eb7e12b9))
* **contract:** switch the frontend to the generated bindings ([#537](https://github.com/hrzlgnm/tca/issues/537)) ([250cb0a](https://github.com/hrzlgnm/tca/commit/250cb0aeb26d6f43cc3d2c220870ee6717c81abc))
* **core:** move reminder window arithmetic into the core ([#480](https://github.com/hrzlgnm/tca/issues/480)) ([824ed69](https://github.com/hrzlgnm/tca/commit/824ed6954a81769755d23a25f54dbe7ee6afa980))
* **core:** one lock helper instead of nine ([#411](https://github.com/hrzlgnm/tca/issues/411)) ([4d4725b](https://github.com/hrzlgnm/tca/commit/4d4725bd0c0af142fb3a384ce223db4a18e0db1b))
* **core:** plan reminder delivery in the core ([#481](https://github.com/hrzlgnm/tca/issues/481)) ([7d468d2](https://github.com/hrzlgnm/tca/commit/7d468d202cdaa22943de235d8afe4be4839b955c))
* **intent:** delete the unused settlement inference ([#555](https://github.com/hrzlgnm/tca/issues/555)) ([1d476cf](https://github.com/hrzlgnm/tca/commit/1d476cfac54ba88377a5cb7f95b574041df84f6e))
* **recurrence:** make RecurrenceView the whole interface ([#460](https://github.com/hrzlgnm/tca/issues/460)) ([7ed0218](https://github.com/hrzlgnm/tca/commit/7ed02181847cffd41843b64816e55c8e6c9619fb))
* **reminders:** drive notifications from the core plan ([#483](https://github.com/hrzlgnm/tca/issues/483)) ([4096d5e](https://github.com/hrzlgnm/tca/commit/4096d5ed63aa7d0af6af717e431dd754b47a6fc0))
* **series:** call the defining component Primary ([#141](https://github.com/hrzlgnm/tca/issues/141)) ([173669f](https://github.com/hrzlgnm/tca/commit/173669fa20b304ee96588585069148a79cb33122))
* **shell:** migrate the setup, subscription and spell commands ([#502](https://github.com/hrzlgnm/tca/issues/502)) ([39b510e](https://github.com/hrzlgnm/tca/commit/39b510e63384fe02ccbba410d4da4ed593a78a5e))
* split Calendar and Time tracking into modules ([#585](https://github.com/hrzlgnm/tca/issues/585)) ([a7bad22](https://github.com/hrzlgnm/tca/commit/a7bad2290c9dd158022b3ad8329cea875686804a))
* **store:** create the Store from one baseline schema ([#629](https://github.com/hrzlgnm/tca/issues/629)) ([1a063df](https://github.com/hrzlgnm/tca/commit/1a063dfc42c03dd1d923a3b8d20ee4092fc96d70))
* **sync:** give Sync outcomes an opaque id ([#408](https://github.com/hrzlgnm/tca/issues/408)) ([7892d51](https://github.com/hrzlgnm/tca/commit/7892d5157693adc1be29ed846b8528d6bc2ca367))
* **sync:** keep queued Calendars in caller order ([#237](https://github.com/hrzlgnm/tca/issues/237)) ([343b2f0](https://github.com/hrzlgnm/tca/commit/343b2f065be96ee9c659d4155d93bf1606997acc))
* **sync:** move the push protocol into its own module ([#497](https://github.com/hrzlgnm/tca/issues/497)) ([68aff6e](https://github.com/hrzlgnm/tca/commit/68aff6ed816d56eebd5e3cfb2a8bbe6adcd41876))
* **sync:** one entry owns the push claim ([#499](https://github.com/hrzlgnm/tca/issues/499)) ([59cca15](https://github.com/hrzlgnm/tca/commit/59cca1506121e629e946bb5c87940ce1b6c29067))
* **sync:** one Resource type for a fetched resource ([#410](https://github.com/hrzlgnm/tca/issues/410)) ([f2c0611](https://github.com/hrzlgnm/tca/commit/f2c061193fa2897d2b6a5ef8e5793acc6709cef0))
* **sync:** retire the sync_account facade ([#492](https://github.com/hrzlgnm/tca/issues/492)) ([de3762e](https://github.com/hrzlgnm/tca/commit/de3762e9a4c240c1e8df690f75d9be5d555122d7))
* **sync:** settle every push at the revision it produced ([#498](https://github.com/hrzlgnm/tca/issues/498)) ([ca52839](https://github.com/hrzlgnm/tca/commit/ca528393f31ca3de158cfcd5b6f10a2642103ff2))
* **time-tracking:** only hide disabled Customers from pickers, don't refuse bookings ([#253](https://github.com/hrzlgnm/tca/issues/253)) ([9ae863b](https://github.com/hrzlgnm/tca/commit/9ae863be81526bc9a9e26927448f96dea9bed3c6))
* **tracking:** derive Tracked from time and key Tracking mappings by Category and login ([#406](https://github.com/hrzlgnm/tca/issues/406)) ([751f9d4](https://github.com/hrzlgnm/tca/commit/751f9d4b9919eddf92f1bcb06ec2f19ff24fbc35))
* **tracking:** one predicate for single-day Time entries ([#493](https://github.com/hrzlgnm/tca/issues/493)) ([68a72d4](https://github.com/hrzlgnm/tca/commit/68a72d429fc5661e264ba99cd5d06f56de75caaa))
* **tracking:** remove the unused stopped-clock signal from Time entry bookings ([#234](https://github.com/hrzlgnm/tca/issues/234)) ([9a1ee3f](https://github.com/hrzlgnm/tca/commit/9a1ee3f204eab20242b959272dd26471ac54413c))
* **ui:** draw the remaining emoji as MDI icons ([#548](https://github.com/hrzlgnm/tca/issues/548)) ([cb0c54e](https://github.com/hrzlgnm/tca/commit/cb0c54e8bea4dbf8ba4d67147ad1e80e32ea2af7))
* **ui:** stop reading error prose ([#504](https://github.com/hrzlgnm/tca/issues/504)) ([24bfae6](https://github.com/hrzlgnm/tca/commit/24bfae67260219f7416b0bb8eb193ef8427c7907))
* **undo:** remove V1 undo and grace period ([#220](https://github.com/hrzlgnm/tca/issues/220)) ([332cdff](https://github.com/hrzlgnm/tca/commit/332cdffc416d58db7cf60268dc19c5c2ab95058b))
* **week:** extract the detail reader into a detail-read module ([#520](https://github.com/hrzlgnm/tca/issues/520)) ([ce61ecd](https://github.com/hrzlgnm/tca/commit/ce61ecd7d157af86af449cbc0da4932d9b390184))
* **week:** extract the range load and month preload ([#522](https://github.com/hrzlgnm/tca/issues/522)) ([8c2095d](https://github.com/hrzlgnm/tca/commit/8c2095d2e2010df9a6d515d7b4334d3762467e7a))
* **week:** extract the Time entry write projections ([#521](https://github.com/hrzlgnm/tca/issues/521)) ([0a3b6f1](https://github.com/hrzlgnm/tca/commit/0a3b6f18162b5a02e4e48874719bf537f464373d))


### Tests

* **core:** migrate subscriptions and account_setup to the shared fake ([#465](https://github.com/hrzlgnm/tca/issues/465)) ([fdb70d9](https://github.com/hrzlgnm/tca/commit/fdb70d9b476b93d19c506c9db4dd07a1594d771a))
* **core:** migrate sync and replay to the shared fake ([#464](https://github.com/hrzlgnm/tca/issues/464)) ([e880fc6](https://github.com/hrzlgnm/tca/commit/e880fc63abadf8d4b502c0114e220723672cb002))
* **core:** migrate time_tracker, tracking and spell to the shared fake ([#466](https://github.com/hrzlgnm/tca/issues/466)) ([a389532](https://github.com/hrzlgnm/tca/commit/a389532eb70903f9fb7104c262b2d35817f6feff))
* **core:** one shared HTTP and DAV fake in tests/support ([#462](https://github.com/hrzlgnm/tca/issues/462)) ([d597135](https://github.com/hrzlgnm/tca/commit/d59713557d5183a3d2ed8cf1fc34e751834d4895))
* **core:** promote the Radicale rig to a reusable support module ([#463](https://github.com/hrzlgnm/tca/issues/463)) ([a456e1a](https://github.com/hrzlgnm/tca/commit/a456e1a34bc7d88c9c0c2e72ed8ea443ecc5a78e))
* **frontend:** migrate the remaining suites to the fake core ([#488](https://github.com/hrzlgnm/tca/issues/488)) ([3813bf6](https://github.com/hrzlgnm/tca/commit/3813bf6df02be317a5f107b7589e531d4b1781a3))
* **invitations:** cover races, cancels and split Series ([#565](https://github.com/hrzlgnm/tca/issues/565)) ([d583784](https://github.com/hrzlgnm/tca/commit/d58378465b510b480164e793bd649210a39407b8))
* **store:** prove one baseline schema equals the migrations ([#627](https://github.com/hrzlgnm/tca/issues/627)) ([8a0c566](https://github.com/hrzlgnm/tca/commit/8a0c5660c8c66d70d3813d461c4fedd3c950bcc2))
* **store:** test migrations against hand-written ones ([#628](https://github.com/hrzlgnm/tca/issues/628)) ([5f49434](https://github.com/hrzlgnm/tca/commit/5f49434efc13e94424494edfd65d7c37d03a06f7))
* **week:** migrate the week suites to the fake core ([#487](https://github.com/hrzlgnm/tca/issues/487)) ([3433f9d](https://github.com/hrzlgnm/tca/commit/3433f9da0367b729d32c03cbad957ff43c3c69ac))
* **week:** one typed fake core for the IPC mock ([#486](https://github.com/hrzlgnm/tca/issues/486)) ([5379549](https://github.com/hrzlgnm/tca/commit/5379549381823a61b2c399dc828b8ffc96ff0bc6))
* **week:** tighten the palette quick-create tests ([#233](https://github.com/hrzlgnm/tca/issues/233)) ([497d5e6](https://github.com/hrzlgnm/tca/commit/497d5e634cedaf047f74e76fc13c67eef437cfdc))


### Build System

* **contract:** fail CI on binding drift and record the ADR ([#538](https://github.com/hrzlgnm/tca/issues/538)) ([6eaf435](https://github.com/hrzlgnm/tca/commit/6eaf435a2c5f38428de69d49eeffacf81984099a))
* **contract:** generate the TypeScript bindings from Rust ([#536](https://github.com/hrzlgnm/tca/issues/536)) ([8fa3e4a](https://github.com/hrzlgnm/tca/commit/8fa3e4adbd71ac82ab10d2ede7c5e6a1da91a305))
* exempt @tauri-apps/* from pnpm's minimumReleaseAge ([#60](https://github.com/hrzlgnm/tca/issues/60)) ([885e349](https://github.com/hrzlgnm/tca/commit/885e3491118f42a0a33473fd0b735c4ce04b1113))


### Continuous Integration

* add CodeRabbit config from zux ([#69](https://github.com/hrzlgnm/tca/issues/69)) ([322d352](https://github.com/hrzlgnm/tca/commit/322d35255b8c5ae77a6678fc0d6eb2bb8bf63c4a))
* add Prettier and actionlint checks from zux ([#74](https://github.com/hrzlgnm/tca/issues/74)) ([9f22ba5](https://github.com/hrzlgnm/tca/commit/9f22ba57e322ea94ac676644d24e983a4cbd7489))
* add release-please and a Conventional Commit PR-title check ([#49](https://github.com/hrzlgnm/tca/issues/49)) ([d5cbfc1](https://github.com/hrzlgnm/tca/commit/d5cbfc17cb2a978125bc849c88ea398bd90e31dc))
* add Renovate config with self-merge ([#51](https://github.com/hrzlgnm/tca/issues/51)) ([a0e96a3](https://github.com/hrzlgnm/tca/commit/a0e96a36d1cb2610d77f1370f5ba18ffd0077327))
* build and publish releases as .deb and AUR packages ([#634](https://github.com/hrzlgnm/tca/issues/634)) ([993c9da](https://github.com/hrzlgnm/tca/commit/993c9da3083e0bcdd6764b60922ea54a08f5cb69))
* cache builds with sccache, main-only rust-cache and a pnpm store cache ([#56](https://github.com/hrzlgnm/tca/issues/56)) ([591b863](https://github.com/hrzlgnm/tca/commit/591b8630a1c736f2c6627004a3f9743fcbf7ffb0))
* check spelling with typos ([#63](https://github.com/hrzlgnm/tca/issues/63)) ([d721546](https://github.com/hrzlgnm/tca/commit/d721546ef480a653a45808c952456e4d09ad77ef))
* don't cancel CI runs on main ([#57](https://github.com/hrzlgnm/tca/issues/57)) ([3abf78d](https://github.com/hrzlgnm/tca/commit/3abf78d51ec6f850faa419cc058b3cb586710c8c))
* incorporate PR title workflow into ci.yml ([#124](https://github.com/hrzlgnm/tca/issues/124)) ([4281d3c](https://github.com/hrzlgnm/tca/commit/4281d3cf22688063fc18d239730037e784fbf9b6))
* keep the aggregate job out of cancelled runs ([#473](https://github.com/hrzlgnm/tca/issues/473)) ([3e994a8](https://github.com/hrzlgnm/tca/commit/3e994a8999d4bf223af153e5ae047f61ce3c7c4b))
* key the PR concurrency group on the base commit too ([#102](https://github.com/hrzlgnm/tca/issues/102)) ([fa50681](https://github.com/hrzlgnm/tca/commit/fa50681d861fe85aae88d627bf58e90418d7979f))
* move PR title check to its own workflow ([#158](https://github.com/hrzlgnm/tca/issues/158)) ([59bbccf](https://github.com/hrzlgnm/tca/commit/59bbccfdda881a9bedd6d9ba871d9a5ed0ec9f80))
* run Rust lint and tests as parallel jobs ([#138](https://github.com/hrzlgnm/tca/issues/138)) ([78630d8](https://github.com/hrzlgnm/tca/commit/78630d8a354bef5acf43210713428ff5b395e15d))
* **rust:** reuse mdns-browser ubuntu-builder container ([#107](https://github.com/hrzlgnm/tca/issues/107)) ([2a8eceb](https://github.com/hrzlgnm/tca/commit/2a8ecebec9d7c2befb253480e99670e8812361db))
* skip the build and test jobs on docs-only changes ([#72](https://github.com/hrzlgnm/tca/issues/72)) ([3ef3fe5](https://github.com/hrzlgnm/tca/commit/3ef3fe54f39434cb64e39a77f1cccf2fc9370614))
* stop cancelling PR title runs ([#474](https://github.com/hrzlgnm/tca/issues/474)) ([7ccece8](https://github.com/hrzlgnm/tca/commit/7ccece85b73e5dd2834b545c44f5055a077be8c2))
* use GitHub auto-merge for Renovate now that tca is public ([#68](https://github.com/hrzlgnm/tca/issues/68)) ([39a38b7](https://github.com/hrzlgnm/tca/commit/39a38b7dc0e4850a4e957322fdd7a679271659bb))
