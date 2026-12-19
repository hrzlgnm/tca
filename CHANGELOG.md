# Changelog

## [0.2.0](https://github.com/hrzlgnm/tca/compare/v0.1.0...v0.2.0) (2026-12-19)


### Features

* **accounts:** add an Advanced checkbox to enter the server URL by hand ([#84](https://github.com/hrzlgnm/tca/issues/84)) ([1b26b90](https://github.com/hrzlgnm/tca/commit/1b26b9078afc4d2877ab808b30bbd5d29be17d46))
* **accounts:** Disabled Calendars and Display names ([#157](https://github.com/hrzlgnm/tca/issues/157)) ([da6ed23](https://github.com/hrzlgnm/tca/commit/da6ed23952e50ebca6ce12dd1ab863d288b51d82))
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
* **editing:** spell check for Event and Time entry text ([#320](https://github.com/hrzlgnm/tca/issues/320)) ([0769182](https://github.com/hrzlgnm/tca/commit/0769182b4ce3c0c148c232854fe6a129f5c12a06))
* **events:** create, view and edit Events from a popover ([#103](https://github.com/hrzlgnm/tca/issues/103)) ([061d4a8](https://github.com/hrzlgnm/tca/commit/061d4a879bf800a7766e49c89462eac5dfbd7645))
* **events:** create, view and edit Events from a popover ([#95](https://github.com/hrzlgnm/tca/issues/95)) ([029547c](https://github.com/hrzlgnm/tca/commit/029547ccff122ea3e673f8259f01a4c218a6f7bc))
* **icons:** add calendar and clock app artwork ([#201](https://github.com/hrzlgnm/tca/issues/201)) ([a5407af](https://github.com/hrzlgnm/tca/commit/a5407afc37c0953c01034414783d2422dc566fad))
* **invitations:** allow deleting Invitations ([#247](https://github.com/hrzlgnm/tca/issues/247)) ([f84b8d5](https://github.com/hrzlgnm/tca/commit/f84b8d516f0ab1e75bb6d11e70bdb7ceaa2182ab))
* **invitations:** answer Invitations with a Reply ([#273](https://github.com/hrzlgnm/tca/issues/273)) ([099c18c](https://github.com/hrzlgnm/tca/commit/099c18c992d4a07c3ccfb8580691203845a99f75))
* **palette:** add New Time entry command ([#343](https://github.com/hrzlgnm/tca/issues/343)) ([9df800b](https://github.com/hrzlgnm/tca/commit/9df800b75a82ec2df56533a28f5538454f57a04b))
* **palette:** show every command shortcut in the palette row ([#358](https://github.com/hrzlgnm/tca/issues/358)) ([aa128d7](https://github.com/hrzlgnm/tca/commit/aa128d7149d6c04e2a0a04677d46cc12489fcf00))
* **reminders:** deliver desktop notifications ([#212](https://github.com/hrzlgnm/tca/issues/212)) ([68a4615](https://github.com/hrzlgnm/tca/commit/68a4615b8b872544364280fe58cfe7c98d79c426))
* **reminders:** offer day-based Reminders for All-day Events ([#223](https://github.com/hrzlgnm/tca/issues/223)) ([b772849](https://github.com/hrzlgnm/tca/commit/b7728499dc81954896e88c4320cf408b890bae99))
* **reminders:** open Reminders at their trigger time, not up to 15 s later ([#310](https://github.com/hrzlgnm/tca/issues/310)) ([01811ac](https://github.com/hrzlgnm/tca/commit/01811ace7db810dc5fb81cc59d5c13730de9f767))
* scaffold the Tauri 2 + Svelte 5 app, core crate, Radicale rig and CI ([#47](https://github.com/hrzlgnm/tca/issues/47)) ([1c565e0](https://github.com/hrzlgnm/tca/commit/1c565e0ae0e4ddbbaeb9cdb29d17911350cd037c))
* **series:** implement Series editing scopes, moves and Calendar moves ([#120](https://github.com/hrzlgnm/tca/issues/120)) ([abe8493](https://github.com/hrzlgnm/tca/commit/abe8493abb721f84f8f9e9d86b90ab8ebc7a94a9))
* **startup:** allow Time tracking without a CalDAV Account ([#352](https://github.com/hrzlgnm/tca/issues/352)) ([54df74b](https://github.com/hrzlgnm/tca/commit/54df74b27e42314f9edcf05de0ac743f98cca3bf))
* **startup:** show Loading accounts and reminders until both are ready ([#354](https://github.com/hrzlgnm/tca/issues/354)) ([47a5a94](https://github.com/hrzlgnm/tca/commit/47a5a941205768c195291b08507d3dd585efab65))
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
* **tracking:** offer the Absence sick note as a Without / With dropdown ([#287](https://github.com/hrzlgnm/tca/issues/287)) ([0242ac9](https://github.com/hrzlgnm/tca/commit/0242ac9280be8392071b1904d8bbc5cc9b0c261b))
* **tracking:** preselect the only available service when booking a Time entry ([#154](https://github.com/hrzlgnm/tca/issues/154)) ([77da62e](https://github.com/hrzlgnm/tca/commit/77da62e2801630c9502304ab310861923fe52289))
* **tray:** keep tca running in the tray with autostart ([#274](https://github.com/hrzlgnm/tca/issues/274)) ([20b052b](https://github.com/hrzlgnm/tca/commit/20b052bae1f2392a01252037c8ff92d2dd3a347e))
* **ui:** add the week view ([#88](https://github.com/hrzlgnm/tca/issues/88)) ([9c88a64](https://github.com/hrzlgnm/tca/commit/9c88a64dfa258af7a5a44ab42406d10db5518721))
* **ui:** distinguish error toasts from ordinary toasts ([#196](https://github.com/hrzlgnm/tca/issues/196)) ([db0a758](https://github.com/hrzlgnm/tca/commit/db0a758b6620e9c3d6f52f4d20bd4325749739b5))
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
* **week:** keep Event and Time entry mutations immediately visible ([#241](https://github.com/hrzlgnm/tca/issues/241)) ([67a4a38](https://github.com/hrzlgnm/tca/commit/67a4a3851d7b7fbfc8568fe9730dd179cfaeef0c))
* **week:** mark Absence booking with an airplane icon ([#345](https://github.com/hrzlgnm/tca/issues/345)) ([c363d83](https://github.com/hrzlgnm/tca/commit/c363d834d2d5221d77a68605607c3c9a3a7c0e77))
* **week:** mark Time entries before the edit lock in the lane ([#334](https://github.com/hrzlgnm/tca/issues/334)) ([137cf12](https://github.com/hrzlgnm/tca/commit/137cf1244cda0a1af85de598fc08836686152c2f))
* **week:** option to hide the weekend ([#142](https://github.com/hrzlgnm/tca/issues/142)) ([7846d53](https://github.com/hrzlgnm/tca/commit/7846d5348daefe1ad5dea70c5140ae743e704641))
* **week:** preload the shown week's month for faster week switching ([#282](https://github.com/hrzlgnm/tca/issues/282)) ([20f27a5](https://github.com/hrzlgnm/tca/commit/20f27a53101cef3ac2bd9b9bc84fa0b0afc08344))
* **week:** preview lane drags, and lay out and label lane entries for reading ([#176](https://github.com/hrzlgnm/tca/issues/176)) ([ae6f2b4](https://github.com/hrzlgnm/tca/commit/ae6f2b44d7f9493ccc6c3884b83bdf6d34e70922))
* **week:** read and set VEVENT CLASS, marking non-public Events ([#289](https://github.com/hrzlgnm/tca/issues/289)) ([480244f](https://github.com/hrzlgnm/tca/commit/480244f24e7efa91f89588e52fcbc60148a64c80))
* **week:** resolve an untouched weekly weekday list by scope ([#332](https://github.com/hrzlgnm/tca/issues/332)) ([f1a9cf2](https://github.com/hrzlgnm/tca/commit/f1a9cf2d65454006e2924b5802d0d4eca170e475))
* **week:** set and change an Event's repeat rule ([#309](https://github.com/hrzlgnm/tca/issues/309)) ([ca2fc93](https://github.com/hrzlgnm/tca/commit/ca2fc930374f1cba85723c5a3aa4b7b4e3470fd8))
* **week:** show a loading indicator while the week loads ([#303](https://github.com/hrzlgnm/tca/issues/303)) ([aa16ba7](https://github.com/hrzlgnm/tca/commit/aa16ba772fe2730806e09a7c8e3535ccfc22c212))
* **week:** show Alt+arrow moves and resizes immediately ([#255](https://github.com/hrzlgnm/tca/issues/255)) ([e628144](https://github.com/hrzlgnm/tca/commit/e62814453ece30175539ae33803fa8a0e62d4678))
* **week:** show new Time entries immediately and undo them ([#211](https://github.com/hrzlgnm/tca/issues/211)) ([b886305](https://github.com/hrzlgnm/tca/commit/b886305720b09827cb6b13ee91a994ef5586f9ca))
* **week:** show per-source sync activity and estimated progress ([#355](https://github.com/hrzlgnm/tca/issues/355)) ([1985655](https://github.com/hrzlgnm/tca/commit/1985655ce597613c8b94ec18f8590a5d317b6e4e))
* **week:** stack Time entry card lines and mark billable by symbol ([#240](https://github.com/hrzlgnm/tca/issues/240)) ([215613f](https://github.com/hrzlgnm/tca/commit/215613f84540681d76d91e7eb5ce43e93da1626b))
* **week:** start the week on the locale's first day, configurable ([#139](https://github.com/hrzlgnm/tca/issues/139)) ([0be246a](https://github.com/hrzlgnm/tca/commit/0be246a92f093049777a8db1b0535ff7c31091bc))
* **week:** switch between Calendar, Calendar + Time entries and Time entries views ([#175](https://github.com/hrzlgnm/tca/issues/175)) ([cd4618e](https://github.com/hrzlgnm/tca/commit/cd4618e7781b7f8b968beeeb96cc1d8496901e50))
* **week:** use 15-minute increments in time pickers ([#244](https://github.com/hrzlgnm/tca/issues/244)) ([6fcf226](https://github.com/hrzlgnm/tca/commit/6fcf2264ae662f8d9b5dd578142530af9617cb17))


### Bug Fixes

* **editing:** allow moving an Event back before its first move settles ([#245](https://github.com/hrzlgnm/tca/issues/245)) ([4424a90](https://github.com/hrzlgnm/tca/commit/4424a90a37b7c8d412a17597a2b2561871df11d7))
* **events:** address CodeAnt's review of [#103](https://github.com/hrzlgnm/tca/issues/103) ([#106](https://github.com/hrzlgnm/tca/issues/106)) ([1b6a987](https://github.com/hrzlgnm/tca/commit/1b6a987ed3fadbb0bea2af60d30fb5449fbff6e4))
* **invitations:** force a resend when Retrying a stored Reply ([#292](https://github.com/hrzlgnm/tca/issues/292)) ([5a8c324](https://github.com/hrzlgnm/tca/commit/5a8c3241203e77126ba9edc12cd44676b4ddb02e))
* **palette:** avoid adding an Event prefix to new titles ([#231](https://github.com/hrzlgnm/tca/issues/231)) ([767b4e3](https://github.com/hrzlgnm/tca/commit/767b4e3241be6ad72d9f1e4a4a557814a2e54daa))
* **palette:** keep the command palette usable when its input loses focus ([#262](https://github.com/hrzlgnm/tca/issues/262)) ([996ef3d](https://github.com/hrzlgnm/tca/commit/996ef3d0e04d43dfa4801f2bf6d574995bd808e8))
* **reminders:** fire no Reminder for a hidden Override ([#340](https://github.com/hrzlgnm/tca/issues/340)) ([bbbaf05](https://github.com/hrzlgnm/tca/commit/bbbaf050cfea45045e47df56bdcd199e44c63e77))
* **spell:** keep the chosen suggestion and case model replacements ([#325](https://github.com/hrzlgnm/tca/issues/325)) ([503782d](https://github.com/hrzlgnm/tca/commit/503782d1044ef56998ff7a408500bb5b00832ac1))
* **store:** never reuse Account and Calendar ids ([#87](https://github.com/hrzlgnm/tca/issues/87)) ([c1434df](https://github.com/hrzlgnm/tca/commit/c1434df21d11d4189765011324add0119e5c09ce))
* **sync:** base an unconfirmed retry's backoff on the stored attempt count ([#236](https://github.com/hrzlgnm/tca/issues/236)) ([abe2457](https://github.com/hrzlgnm/tca/commit/abe2457cd35d3855ba037b2285991a78d23a94fd))
* **sync:** keep the answered Invitation's UID through a Reply's replay ([#299](https://github.com/hrzlgnm/tca/issues/299)) ([50c64e5](https://github.com/hrzlgnm/tca/commit/50c64e59315976eef9af2571885dd290a444fdcc))
* **sync:** refuse undo for a push claim left by a crashed run ([#119](https://github.com/hrzlgnm/tca/issues/119)) ([f465209](https://github.com/hrzlgnm/tca/commit/f465209bcf70904df05de8a610c45a2415397777))
* **sync:** refuse undo while a push has the change in flight ([#91](https://github.com/hrzlgnm/tca/issues/91)) ([0613676](https://github.com/hrzlgnm/tca/commit/0613676a9b6745ce1cd5ddff25fcd6d92e18ce13))
* **sync:** replay outcomes missed by the week view ([#178](https://github.com/hrzlgnm/tca/issues/178)) ([7c53bca](https://github.com/hrzlgnm/tca/commit/7c53bcad558824f0fbb1497b1e9fb3db7de5095a))
* **sync:** serialize overlapping sync runs per Calendar ([#92](https://github.com/hrzlgnm/tca/issues/92)) ([e222e34](https://github.com/hrzlgnm/tca/commit/e222e34fc413a7b72565043914c9d3213cbd8725))
* **tracking:** check Absences for the submitted booking span ([#300](https://github.com/hrzlgnm/tca/issues/300)) ([d064f1c](https://github.com/hrzlgnm/tca/commit/d064f1c1130716f247451567cef6f6128432ff18))
* **tracking:** keep a Time entry attached when a Primary's recurrence identity changes ([#329](https://github.com/hrzlgnm/tca/issues/329)) ([5e6603a](https://github.com/hrzlgnm/tca/commit/5e6603a2d0ae9e61d3047e538964b2b39ab72c39))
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
* **week:** draw no Absence in Calendar-only view ([#326](https://github.com/hrzlgnm/tca/issues/326)) ([db3e17c](https://github.com/hrzlgnm/tca/commit/db3e17c476e3b1afd1be8449879f55c3f67aab51))
* **week:** drop text selection left by drags ([#250](https://github.com/hrzlgnm/tca/issues/250)) ([e11ee6d](https://github.com/hrzlgnm/tca/commit/e11ee6dfe708418d3f0e02f866c8de03d1e45a86))
* **week:** drop the airplane from the Absence palette row ([#349](https://github.com/hrzlgnm/tca/issues/349)) ([a1def74](https://github.com/hrzlgnm/tca/commit/a1def74ec90f8f32d6e19fcc396e44d5a3244d3d))
* **week:** honor reduced motion in the week view's transitions ([#114](https://github.com/hrzlgnm/tca/issues/114)) ([9e23210](https://github.com/hrzlgnm/tca/commit/9e232102e1127bde3a19b9f9da44c561e37ec4ab))
* **week:** keep a popover still when its own fields scroll ([#321](https://github.com/hrzlgnm/tca/issues/321)) ([6660305](https://github.com/hrzlgnm/tca/commit/666030544d6edda56183f8ddd68ce40847723766))
* **week:** route edit and delete to a retained Override's own component ([#327](https://github.com/hrzlgnm/tca/issues/327)) ([f430374](https://github.com/hrzlgnm/tca/commit/f4303740767b5cc0877e0ced42ff88e53a233f92))
* **week:** say "Updated" after editing or moving a Time entry ([#230](https://github.com/hrzlgnm/tca/issues/230)) ([0556ff7](https://github.com/hrzlgnm/tca/commit/0556ff7cc2747a5bc364fd13c787268087043673))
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


### Documentation

* add agent git workflow from mex ([#61](https://github.com/hrzlgnm/tca/issues/61)) ([898d342](https://github.com/hrzlgnm/tca/commit/898d34271d94cda8f49cd37df70b259213b890c8))
* **adr:** record dictionary-first spell-check design ([#152](https://github.com/hrzlgnm/tca/issues/152)) ([509b8ac](https://github.com/hrzlgnm/tca/commit/509b8ac50b328c2bf18f732a0afcc7c76ade20c0))
* **adr:** require WCAG AA text contrast ([#306](https://github.com/hrzlgnm/tca/issues/306)) ([454b433](https://github.com/hrzlgnm/tca/commit/454b4334d749e23a5c9825e4e6524a1fea0e9704))
* **agents:** claim issues by assignee so parallel agents don't collide ([#151](https://github.com/hrzlgnm/tca/issues/151)) ([4c8184d](https://github.com/hrzlgnm/tca/commit/4c8184d91b04bc7eb6ae7f41a3aedea810c62a21))
* **agents:** document stacked PRs with gh stack ([#96](https://github.com/hrzlgnm/tca/issues/96)) ([aa2f301](https://github.com/hrzlgnm/tca/commit/aa2f3017fa50896134707f8a1774df4eb9f44a9d))
* **agents:** open PRs ready for review, never as drafts ([#71](https://github.com/hrzlgnm/tca/issues/71)) ([a32a48e](https://github.com/hrzlgnm/tca/commit/a32a48e1dac3683aca4d52e574dba2d423cfa640))
* **coffee-break:** record Coffee break and Absence automation model ([#160](https://github.com/hrzlgnm/tca/issues/160)) ([357b9e7](https://github.com/hrzlgnm/tca/commit/357b9e7f4f6cd9c2f854be3fd48bd142f93d5ac2))
* record Disabled Calendars and Display names ([#156](https://github.com/hrzlgnm/tca/issues/156)) ([5749a9d](https://github.com/hrzlgnm/tca/commit/5749a9d5f14e9d54f54851d1fbdf0b8152ffcaf8))
* require CI's exact clippy command for Rust changes ([#125](https://github.com/hrzlgnm/tca/issues/125)) ([b805f95](https://github.com/hrzlgnm/tca/commit/b805f9590eb19c87eba6d24248b41464a55daaf0))
* require formatting frontend changes before pushing ([#121](https://github.com/hrzlgnm/tca/issues/121)) ([aa96605](https://github.com/hrzlgnm/tca/commit/aa966058aa5290d92f47b6886abfcb3c7b643805))
* **research:** Clockodo absence types by user rights ([#150](https://github.com/hrzlgnm/tca/issues/150)) ([b1ead51](https://github.com/hrzlgnm/tca/commit/b1ead51b1e5ca1f776dfc94d138a70f9f4879d83))
* tell agents the core tests need the Radicale rig ([#330](https://github.com/hrzlgnm/tca/issues/330)) ([27c3df2](https://github.com/hrzlgnm/tca/commit/27c3df2b365269b63442e1fd2e9b0548524fc906))
* **ui:** require app-styled form controls ([#294](https://github.com/hrzlgnm/tca/issues/294)) ([5b689df](https://github.com/hrzlgnm/tca/commit/5b689df94df3b2b6856c54bcb460f362e71832b9))
* warn Clockodo Clock users that tca is not for them ([#149](https://github.com/hrzlgnm/tca/issues/149)) ([f0427a5](https://github.com/hrzlgnm/tca/commit/f0427a5efbbafd60f595bfeca4ad9f21563139d5))
* **webview:** never enable webview devtools ([#166](https://github.com/hrzlgnm/tca/issues/166)) ([de23096](https://github.com/hrzlgnm/tca/commit/de23096d94a88360bdbb00ce4a3ac19fd65c7927))


### Styles

* **prettier:** exclude release-please-managed JSON files ([#135](https://github.com/hrzlgnm/tca/issues/135)) ([9726a5f](https://github.com/hrzlgnm/tca/commit/9726a5f34d293f191962e48d7e59e5abb692c16b))


### Miscellaneous Chores

* add the MIT license and SPDX headers, checked in CI ([#73](https://github.com/hrzlgnm/tca/issues/73)) ([bb37bfd](https://github.com/hrzlgnm/tca/commit/bb37bfd5236acce588abcab0a8722eafb4cfaa9b))


### Code Refactoring

* **accounts:** rename Account label to email_address ([#251](https://github.com/hrzlgnm/tca/issues/251)) ([8a67749](https://github.com/hrzlgnm/tca/commit/8a677496f7e6586afe5f0db2f9e44ac4a94693ca))
* **contract:** expand week-view Events serially ([#338](https://github.com/hrzlgnm/tca/issues/338)) ([1555831](https://github.com/hrzlgnm/tca/commit/1555831bc6bf15a42f8559edae3ad76fde691874))
* **series:** call the defining component Primary ([#141](https://github.com/hrzlgnm/tca/issues/141)) ([173669f](https://github.com/hrzlgnm/tca/commit/173669fa20b304ee96588585069148a79cb33122))
* **sync:** keep queued Calendars in caller order ([#237](https://github.com/hrzlgnm/tca/issues/237)) ([343b2f0](https://github.com/hrzlgnm/tca/commit/343b2f065be96ee9c659d4155d93bf1606997acc))
* **time-tracking:** only hide disabled Customers from pickers, don't refuse bookings ([#253](https://github.com/hrzlgnm/tca/issues/253)) ([9ae863b](https://github.com/hrzlgnm/tca/commit/9ae863be81526bc9a9e26927448f96dea9bed3c6))
* **tracking:** remove the unused stopped-clock signal from Time entry bookings ([#234](https://github.com/hrzlgnm/tca/issues/234)) ([9a1ee3f](https://github.com/hrzlgnm/tca/commit/9a1ee3f204eab20242b959272dd26471ac54413c))
* **undo:** remove V1 undo and grace period ([#220](https://github.com/hrzlgnm/tca/issues/220)) ([332cdff](https://github.com/hrzlgnm/tca/commit/332cdffc416d58db7cf60268dc19c5c2ab95058b))


### Tests

* **week:** tighten the palette quick-create tests ([#233](https://github.com/hrzlgnm/tca/issues/233)) ([497d5e6](https://github.com/hrzlgnm/tca/commit/497d5e634cedaf047f74e76fc13c67eef437cfdc))


### Build System

* exempt @tauri-apps/* from pnpm's minimumReleaseAge ([#60](https://github.com/hrzlgnm/tca/issues/60)) ([885e349](https://github.com/hrzlgnm/tca/commit/885e3491118f42a0a33473fd0b735c4ce04b1113))


### Continuous Integration

* add CodeRabbit config from zux ([#69](https://github.com/hrzlgnm/tca/issues/69)) ([322d352](https://github.com/hrzlgnm/tca/commit/322d35255b8c5ae77a6678fc0d6eb2bb8bf63c4a))
* add Prettier and actionlint checks from zux ([#74](https://github.com/hrzlgnm/tca/issues/74)) ([9f22ba5](https://github.com/hrzlgnm/tca/commit/9f22ba57e322ea94ac676644d24e983a4cbd7489))
* add release-please and a Conventional Commit PR-title check ([#49](https://github.com/hrzlgnm/tca/issues/49)) ([d5cbfc1](https://github.com/hrzlgnm/tca/commit/d5cbfc17cb2a978125bc849c88ea398bd90e31dc))
* add Renovate config with self-merge ([#51](https://github.com/hrzlgnm/tca/issues/51)) ([a0e96a3](https://github.com/hrzlgnm/tca/commit/a0e96a36d1cb2610d77f1370f5ba18ffd0077327))
* cache builds with sccache, main-only rust-cache and a pnpm store cache ([#56](https://github.com/hrzlgnm/tca/issues/56)) ([591b863](https://github.com/hrzlgnm/tca/commit/591b8630a1c736f2c6627004a3f9743fcbf7ffb0))
* check spelling with typos ([#63](https://github.com/hrzlgnm/tca/issues/63)) ([d721546](https://github.com/hrzlgnm/tca/commit/d721546ef480a653a45808c952456e4d09ad77ef))
* don't cancel CI runs on main ([#57](https://github.com/hrzlgnm/tca/issues/57)) ([3abf78d](https://github.com/hrzlgnm/tca/commit/3abf78d51ec6f850faa419cc058b3cb586710c8c))
* incorporate PR title workflow into ci.yml ([#124](https://github.com/hrzlgnm/tca/issues/124)) ([4281d3c](https://github.com/hrzlgnm/tca/commit/4281d3cf22688063fc18d239730037e784fbf9b6))
* key the PR concurrency group on the base commit too ([#102](https://github.com/hrzlgnm/tca/issues/102)) ([fa50681](https://github.com/hrzlgnm/tca/commit/fa50681d861fe85aae88d627bf58e90418d7979f))
* move PR title check to its own workflow ([#158](https://github.com/hrzlgnm/tca/issues/158)) ([59bbccf](https://github.com/hrzlgnm/tca/commit/59bbccfdda881a9bedd6d9ba871d9a5ed0ec9f80))
* run Rust lint and tests as parallel jobs ([#138](https://github.com/hrzlgnm/tca/issues/138)) ([78630d8](https://github.com/hrzlgnm/tca/commit/78630d8a354bef5acf43210713428ff5b395e15d))
* **rust:** reuse mdns-browser ubuntu-builder container ([#107](https://github.com/hrzlgnm/tca/issues/107)) ([2a8eceb](https://github.com/hrzlgnm/tca/commit/2a8ecebec9d7c2befb253480e99670e8812361db))
* skip the build and test jobs on docs-only changes ([#72](https://github.com/hrzlgnm/tca/issues/72)) ([3ef3fe5](https://github.com/hrzlgnm/tca/commit/3ef3fe54f39434cb64e39a77f1cccf2fc9370614))
* use GitHub auto-merge for Renovate now that tca is public ([#68](https://github.com/hrzlgnm/tca/issues/68)) ([39a38b7](https://github.com/hrzlgnm/tca/commit/39a38b7dc0e4850a4e957322fdd7a679271659bb))
