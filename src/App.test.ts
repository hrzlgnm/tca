// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { render, screen } from "@testing-library/svelte";
import { expect, test } from "vitest";
import App from "./App.svelte";

test("app shell renders the main region", () => {
  render(App);
  expect(screen.getByRole("main")).toBeTruthy();
});
