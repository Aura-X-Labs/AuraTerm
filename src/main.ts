import { createApp } from "vue";
import App from "./App.vue";
import { invoke } from "@tauri-apps/api/core";
import { i18n, setLanguage } from "./i18n";

// Best-guess locale from the system before settings load; App.vue re-applies
// the persisted preference once `get_settings` resolves.
setLanguage("system");

// Get startup directory from command line args
let startupDir: string | null = null;
invoke<string | null>("get_startup_dir").then((dir) => {
  startupDir = dir;
}).catch((error) => {
  console.error("Failed to get startup dir:", error);
});

// Expose startup directory globally for access in components
declare global {
  interface Window {
    getStartupDir: () => string | null;
  }
}
window.getStartupDir = () => startupDir;

createApp(App).use(i18n).mount("#root");
