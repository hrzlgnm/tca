<script lang="ts">
  // Reminder sounds (#554): whether Reminder notifications ask the desktop
  // for a sound. A local preference of this installation, never Calendar
  // data; the notification server owns playback and theming.
  import { onMount } from 'svelte'
  import { commands } from '../contract'
  import { createPending } from '../shared/pending.svelte'

  let { working = $bindable(false) }: { working?: boolean } = $props()

  // What the store last confirmed, and what the switch shows: the two
  // differ only while an optimistic flip is in flight.
  let stored = $state(true)
  let enabled = $state(true)
  // Whether the stored value has been read: before that, a flip has nothing
  // to save against.
  let ready = $state(false)
  // The value an in-flight save is writing, so a second click shows that
  // rather than the older stored value.
  let saving = $state<boolean | null>(null)
  let switchInput = $state<HTMLInputElement>()
  const pending = createPending()
  // Only a save counts: leaving during the first read hides no answer, and
  // locking the dialog as it opens would drop the keyboard's focus.
  $effect(() => {
    working = ready && pending.working
  })
  // Until the stored value is known (and after a failed read), the switch
  // shows mixed rather than claiming a definite on.
  $effect(() => {
    if (switchInput) switchInput.indeterminate = !ready
  })

  onMount(() => {
    void pending
      .run(async () => {
        stored = await commands.getReminderSound()
      })
      .then(() => {
        // After the read settles, so it never overwrites a flip made while
        // it ran. A failed read keeps the switch locked (with the error
        // shown): saving would act on a value nobody knows.
        if (pending.error) return
        enabled = stored
        ready = true
      })
  })

  function toggle(): void {
    // A read or save still in flight owns the switch: show the value being
    // saved (or the stored one before the read), not a flip it would drop.
    if (!ready || pending.busy) {
      enabled = saving ?? stored
      // The browser clears a mixed switch on activation, and `ready` did not
      // change, so the effect above won't put it back: restore it here.
      if (switchInput) switchInput.indeterminate = !ready
      return
    }
    const wanted = enabled
    saving = wanted
    void pending.run(async () => {
      try {
        await commands.setReminderSound(wanted)
        stored = wanted
        // A second click during the save was discarded: settle the switch
        // on what was actually stored, never on the flip it dropped.
        enabled = wanted
      } catch (err) {
        // The switch never lies about what will happen: a refused save
        // shows the stored value again, and the error below says why.
        enabled = stored
        throw err
      } finally {
        saving = null
      }
      pending.notice = wanted ? 'Reminder sounds are on.' : 'Reminder sounds are off.'
    })
  }
</script>

<section class="reminder-sound" aria-labelledby="reminder-sound-title">
  <h2 id="reminder-sound-title">Reminders</h2>
  <label class="row">
    <input
      type="checkbox"
      bind:this={switchInput}
      bind:checked={enabled}
      aria-disabled={!ready || pending.busy}
      onchange={toggle}
    />
    Play a sound for Reminders
  </label>
  <p class="meta">
    Reminders ask the desktop for its alarm sound; the desktop's notification settings decide
    whether and how it plays.
  </p>
  {#if pending.error}
    <p class="error" role="alert">{pending.error.message}</p>
  {/if}
  {#if pending.notice}
    <p role="status">{pending.notice}</p>
  {/if}
</section>
