import { modelsStore } from "../features/models/state";
import { modelChoices, refreshModelChoices } from "../features/models/choices";
import { pluginsStore } from "../features/plugins/state";
import { cursorStore } from "../features/cursor/state";
import { cursorUpdateStore } from "../features/cursor/updateState";
import { callsStore } from "../features/calls/state";
import { settingsStore } from "../features/settings/state";
export async function initializeApp() {
  await cursorStore.refresh();
}
export async function refreshPage(path: string) {
  switch (path) {
    case "/models":
      await Promise.allSettled([modelsStore.refresh(), refreshModelChoices()]);
      break;
    case "/providers":
      await Promise.allSettled([pluginsStore.refresh(), settingsStore.refreshPorts()]);
      break;
    case "/calls":
      await callsStore.refreshCalls();
      break;
    case "/settings": {
      const reads = [settingsStore.refresh()];
      const choices = modelChoices.getSnapshot();
      const update = cursorUpdateStore.getSnapshot();
      if (choices.catalog || choices.error) reads.push(refreshModelChoices());
      if (update.status || update.error) reads.push(cursorUpdateStore.refresh());
      await Promise.allSettled(reads);
      break;
    }
    case "/":
      await settingsStore.refreshPricing();
      break;
  }
}
