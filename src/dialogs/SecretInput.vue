<script setup lang="ts">
import { ref } from "vue";
import { t } from "../i18n";

defineOptions({ inheritAttrs: false });

withDefaults(defineProps<{
  /** Tighter metrics, for use inside a jump host / automation card. */
  compact?: boolean;
}>(), {
  compact: false,
});

/** The secret. Masked until the user asks to see it; the choice is per field
 *  and resets whenever the field is mounted again (e.g. the editor reopens). */
const model = defineModel<string | undefined>();
const revealed = ref(false);

function onInput(event: Event) {
  model.value = (event.target as HTMLInputElement).value;
}
</script>

<template>
  <div class="secret-input" :class="{ compact }">
    <input
      v-bind="$attrs"
      :type="revealed ? 'text' : 'password'"
      :value="model ?? ''"
      autocomplete="off"
      autocapitalize="none"
      autocorrect="off"
      spellcheck="false"
      @input="onInput"
    >
    <button
      type="button"
      class="secret-input-toggle"
      :aria-pressed="revealed"
      :aria-label="revealed ? t('secretInput.hide') : t('secretInput.show')"
      :title="revealed ? t('secretInput.hide') : t('secretInput.show')"
      @click="revealed = !revealed"
    >
      <svg v-if="revealed" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94" />
        <path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19" />
        <path d="M14.12 14.12a3 3 0 1 1-4.24-4.24" />
        <line x1="1" y1="1" x2="23" y2="23" />
      </svg>
      <svg v-else width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
        <circle cx="12" cy="12" r="3" />
      </svg>
    </button>
  </div>
</template>

<style scoped>
.secret-input {
  position: relative;
  display: flex;
  width: 100%;
  min-width: 0;
}

.secret-input input {
  flex: 1;
  min-width: 0;
  width: 100%;
  box-sizing: border-box;
  background: var(--app-input-bg);
  border: 1px solid var(--app-border);
  border-radius: 4px;
  padding: 8px 34px 8px 10px;
  color: var(--app-text);
  font-size: 0.9rem;
  outline: none;
}

.secret-input.compact input {
  padding: 7px 32px 7px 7px;
  font-size: inherit;
}

.secret-input input:focus {
  border-color: var(--app-border-accent);
}

.secret-input-toggle {
  position: absolute;
  top: 50%;
  right: 4px;
  transform: translateY(-50%);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--app-text-muted);
  cursor: pointer;
}

.secret-input-toggle:hover,
.secret-input-toggle:focus-visible {
  color: var(--app-text);
  background: var(--app-surface-0);
}
</style>
