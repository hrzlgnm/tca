// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mount } from 'svelte'
import './tokens.css'
import './fields.css'
import App from './App.svelte'
import { installDragGuard } from './drag-guard'
import { preloadDictionaries } from './spell/check'
import { restoreTheme } from './theme'

installDragGuard()
restoreTheme()
// Parsing the spelling dictionaries takes half a second: do it while the
// app is idle, not when the first Event dialog opens.
if ('requestIdleCallback' in window) requestIdleCallback(() => preloadDictionaries())
else setTimeout(preloadDictionaries, 200)

export default mount(App, { target: document.body })
