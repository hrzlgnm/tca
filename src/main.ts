// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mount } from 'svelte'
import './tokens.css'
import App from './App.svelte'
import { installDragGuard } from './drag-guard'
import { restoreTheme } from './theme'

installDragGuard()
restoreTheme()

export default mount(App, { target: document.body })
