// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { mount } from 'svelte'
import './tokens.css'
import App from './App.svelte'
import { restoreTheme } from './theme'

restoreTheme()

export default mount(App, { target: document.body })
