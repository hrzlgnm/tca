<script lang="ts">
  import { t } from './i18n/i18n.svelte'
  import { tick } from 'svelte'
  import AboutDialog from './AboutDialog.svelte'
  import Accounts, { type AccountsFocus } from './Accounts.svelte'
  import AccountsLoading from './AccountsLoading.svelte'
  import Settings, { type SettingsTab } from './Settings.svelte'
  import TimeTracker from './time-tracking/TimeTracker.svelte'
  import { commands, displayZone, events, onCoreEvent } from './contract'
  import { wrapTab } from './shared/focus'
  import Popover from './shared/Popover.svelte'
  import UpdatePrompt from './update/UpdatePrompt.svelte'
  import { createUpdates } from './update/updates.svelte'
  import WeekView from './week/WeekView.svelte'
  import { settingsChord } from './keys'

  const m = $derived(t().app)

  const updates = createUpdates()

  // Setup is the first screen until there is something to show: an Account
  // or a connected Time tracker. Then the week view owns the window, and
  // Settings opens over it, from the palette or its chord.
  let screen = $state<'loading' | 'setup' | 'week'>('loading')
  let settingsOpen = $state(false)
  // Counts openings: one during the closing transition revives the dialog
  // still fading out, whose Settings must start over.
  let settingsOpenings = $state(0)
  // Something in Settings is still running: leaving would hide its answer.
  let settingsWorking = $state(false)
  // The same for the two parts of first-run setup.
  let accountsWorking = $state(false)
  let trackerWorking = $state(false)
  let aboutOpen = $state(false)
  // Counts openings, as for Settings: one during the closing transition
  // must take the focus and read the version again.
  let aboutOpenings = $state(0)
  let aboutAnchor = $state<Element | null>(null)
  /** A dialog of the shell's own is over the week. */
  const covered = $derived(settingsOpen || aboutOpen)
  let settingsAnchor = $state<Element | null>(null)
  let settingsTab = $state<SettingsTab>('preferences')
  // Where the keyboard lands when Settings opens: the Subscription form
  // when the user asked to subscribe.
  let settingsFocus = $state<AccountsFocus | null>(null)

  // The Display zone is the system's, which can change while tca is open
  // (travel, a manual change): looked at again on focus and every minute.
  let zone = $state(displayZone())
  const checkZone = () => {
    const current = displayZone()
    if (current !== zone) zone = current
  }
  $effect(() => {
    const tick = setInterval(checkZone, 60_000)
    return () => clearInterval(tick)
  })

  /** Resolves once the initial Reminder catch-up has been planned: the
   * event for a webview listening in time, the command for one that started
   * late. A failed registration or query counts as settled, so a broken
   * signal degrades to the old startup instead of hanging it. */
  function remindersSettled(): Promise<void> {
    return new Promise((resolve) => {
      let unlisten: (() => void) | undefined
      let done = false
      const settle = () => {
        if (done) return
        done = true
        unlisten?.()
        resolve()
      }
      const stop = onCoreEvent(events.startupRemindersReady, settle)
      // Register, then query: a readiness landing in the gap is read by the
      // command instead of missed by the listener.
      void stop
        .then(
          (unlistenEvent) => (unlisten = unlistenEvent),
          // No listener to learn from later: a broken signal is ready,
          // never a hang on the loading screen.
          () => settle(),
        )
        .then(() => {
          if (done) {
            unlisten?.()
            return
          }
          commands.startupRemindersReady().then(
            (ready) => ready && settle(),
            () => settle(),
          )
        })
    })
  }

  /** The startup decision, run once: the week view whenever there is
   * something to show, an Account, a Subscription or a Time tracker (one that needs login
   * again still counts as connected). A failed Time tracker read is no
   * Time tracker; a failed Account read keeps setup first, which says what
   * is wrong with the store. */
  async function decide() {
    // Both reads start together; the tracker answer is only awaited when
    // the Account list is empty and it alone can decide. Its failure is no
    // Time tracker, never an unhandled rejection.
    const trackerRead = commands.getClockodoStatus().catch(() => null)
    // A Subscription is something to show too, with no Account at all.
    const calendarsRead = commands.listCalendars().catch(() => [])
    // The initial Reminder catch-up runs behind this screen: leave it only
    // once that plan has settled too, whatever settles first.
    const reminders = remindersSettled()
    let accounts
    try {
      accounts = await commands.listAccounts()
    } catch {
      // Account setup says what is wrong with the store, after Reminders.
      await reminders
      screen = 'setup'
      return
    }
    const tracker = accounts.length ? null : await trackerRead
    const subscribed = accounts.length ? false : (await calendarsRead).length > 0
    await reminders
    screen = accounts.length || tracker || subscribed ? 'week' : 'setup'
  }
  decide()

  /** Setup is an option, not a gate: the week view opens regardless, and
   * the keyboard lands on its Commands button, which stays (the setup
   * button that was pressed is gone). */
  async function openWeek() {
    screen = 'week'
    await focusCommands()
  }

  let calendar = $state<HTMLElement>()

  /** Focuses the Commands button, once the week is there and not inert. */
  async function focusCommands() {
    await tick()
    calendar?.querySelector<HTMLElement>('.cmd')?.focus()
  }

  function openSettings(anchor: Element | null, tab: SettingsTab, focus?: AccountsFocus) {
    settingsAnchor = anchor
    settingsTab = tab
    settingsFocus = focus ?? null
    settingsOpenings++
    settingsOpen = true
  }

  async function closeSettings() {
    if (settingsWorking) return
    settingsOpen = false
    settingsAnchor = null
    // Back on a control that stays: whatever opened Settings (the palette)
    // is gone.
    await focusCommands()
  }

  function openAbout(anchor: Element | null) {
    aboutAnchor = anchor
    aboutOpenings++
    aboutOpen = true
  }

  async function closeAbout() {
    // Pressed again as it fades out: the focus is already back.
    if (!aboutOpen) return
    aboutOpen = false
    await focusCommands()
  }

  /** The platform's settings chord (Ctrl+, / Cmd+,) opens Settings: never
   * closes it, and never stacks it on a dialog that already has the keyboard
   * (the palette, an editor, a Track dialog), as Ctrl+K waits there too. */
  function openOnSettingsChord(event: KeyboardEvent) {
    if (!settingsChord.match(event)) return
    if (screen !== 'week' || settingsOpen) return
    if (document.querySelector('[role="dialog"]')) return
    event.preventDefault()
    // The same spot the palette's Settings command points at.
    openSettings(calendar?.querySelector('.cmd') ?? null, 'preferences')
  }

  /** Escape closes; Tab wraps around inside the dialog. */
  function dialogKeys(event: KeyboardEvent) {
    if (event.key === 'Escape') {
      closeSettings()
      return
    }
    wrapTab(event)
  }
</script>

<svelte:window onfocus={checkZone} onkeydown={openOnSettingsChord} />

<main>
  <div inert={covered}>
    <UpdatePrompt {updates} />
  </div>
  <div class="screen">
    {#if screen === 'loading'}
      <div class="startup">
        <AccountsLoading label={m.loadingStartup} />
      </div>
    {:else if screen === 'setup'}
      <!-- The same config surface as the Settings dialog, so its controls
         wear the same field style. -->
      <div class="config">
        <Accounts bind:working={accountsWorking} />
        <p class="next">{m.clockodoAlone}</p>
        <TimeTracker bind:working={trackerWorking} />
        <p class="next">
          <button onclick={openWeek} disabled={accountsWorking || trackerWorking}>
            {m.openWeek}
          </button>
        </p>
      </div>
    {:else if screen === 'week'}
      <div class="calendar" inert={covered} bind:this={calendar}>
        <WeekView
          {zone}
          paused={covered}
          onsettings={openSettings}
          onabout={openAbout}
          oncheckforupdates={updates.supported ? updates.check : undefined}
          updateBusy={updates.busy}
          onrestart={updates.restartPending ? updates.restart : undefined}
        />
      </div>
      {#if aboutOpen}
        {#key aboutOpenings}
          <AboutDialog anchor={aboutAnchor} onclose={closeAbout} />
        {/key}
      {/if}
      {#if settingsOpen}
        <Popover
          anchor={settingsAnchor}
          label={m.settings}
          width="60%"
          minWidth={960}
          onclose={closeSettings}
          closeOnOutsidePointer={false}
          modal={true}
          initialFocus={true}
          onkeydown={dialogKeys}
          className="config"
        >
          <button class="back" onclick={closeSettings} disabled={settingsWorking}>
            {m.back}
          </button>
          {#key settingsOpenings}
            <Settings tab={settingsTab} focus={settingsFocus} bind:working={settingsWorking} />
          {/key}
        </Popover>
      {/if}
    {/if}
  </div>
</main>

<style>
  main {
    display: flex;
    flex-direction: column;
    height: 100vh;
  }
  /* What the update prompt leaves of the window, which the Week view fills. */
  .screen {
    flex: 1;
    min-height: 0;
  }
  .calendar {
    height: 100%;
  }
  .next,
  .startup {
    max-width: 48rem;
    margin: 0 auto;
    padding: 0 1rem;
  }
  .startup {
    margin-top: 2rem;
  }
  :global(.config button) {
    min-height: 32px;
    box-sizing: border-box;
    border: 1px solid var(--muted);
    border-radius: 8px;
    background: transparent;
    color: var(--fg);
    font: inherit;
    font-size: 12.5px;
    cursor: pointer;
  }
  :global(.config button:disabled) {
    /* The same softened foreground as the palette and view switch: 0.55
       blends below AA in the light theme (ADR 0014). */
    opacity: 0.75;
    cursor: not-allowed;
  }
  :global(.config .setup button) {
    width: 100%;
  }
  :global(.config .quiet) {
    /* Small must-read text: --muted misses AA on the dark surface (ADR 0014). */
    color: var(--fg);
  }
  .back {
    position: absolute;
    z-index: 1;
    top: 14px;
    right: 16px;
    padding: 6px 9px;
    min-height: 28px;
    font-size: 12px;
    background: var(--surface);
  }
</style>
