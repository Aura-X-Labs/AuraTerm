<template>
  <div v-if="isOpen" class="dialog-overlay" @click.self="handleCancel">
    <div class="dialog-container">
      <div class="dialog-header">
        <h2>{{ $t('masterPassword.unlockTitle') }}</h2>
        <button class="close-btn" @click="handleCancel">×</button>
      </div>

      <div class="dialog-body">
        <p class="description">{{ $t('masterPassword.unlockDesc') }}</p>

        <div class="form-group">
          <label for="unlockPassword">{{ $t('masterPassword.masterPassword') }}</label>
          <input
            id="unlockPassword"
            v-model="password"
            type="password"
            :placeholder="$t('masterPassword.enterPassword')"
            @keyup.enter="handleUnlock"
          />
          <div v-if="errorMessage" class="error-msg">
            {{ errorMessage }}
          </div>
        </div>

        <label v-if="rememberAvailable" class="remember-row">
          <input v-model="remember" type="checkbox" />
          <span>{{ $t('masterPassword.rememberDevice') }}</span>
        </label>
      </div>

      <div class="dialog-footer">
        <button class="btn btn-secondary" @click="handleCancel">
          {{ $t('masterPassword.exitApp') }}
        </button>
        <button
          :class="['btn', 'btn-primary', { disabled: !isFormValid }]"
          :disabled="!isFormValid"
          @click="handleUnlock"
        >
          {{ $t('masterPassword.unlock') }}
        </button>
      </div>

      <div v-if="isLoading" class="loading-overlay">
        <div class="spinner"></div>
        <p>{{ $t('masterPassword.processing') }}</p>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, ref } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { t } from '../i18n'

interface Props {
  isOpen: boolean
  /** Whether the OS keychain "remember" option is supported (macOS/Windows). */
  rememberAvailable?: boolean
}

interface Emits {
  (e: 'unlocked'): void
  (e: 'cancel'): void
}

defineProps<Props>()
const emit = defineEmits<Emits>()

const password = ref('')
const errorMessage = ref('')
const isLoading = ref(false)
const remember = ref(false)

const isFormValid = computed(() => password.value.length >= 8)

const handleUnlock = async () => {
  if (!password.value) {
    errorMessage.value = t('masterPassword.enterMasterPassword')
    return
  }

  isLoading.value = true
  errorMessage.value = ''

  try {
    const verified = await invoke<boolean>('verify_master_password', {
      password: password.value,
      remember: remember.value,
    })

    if (verified) {
      emit('unlocked')
      resetForm()
    } else {
      errorMessage.value = t('masterPassword.wrongPassword')
    }
  } catch (error) {
    errorMessage.value = t('masterPassword.verifyFailed', { error: String(error) })
  } finally {
    isLoading.value = false
  }
}

const handleCancel = () => {
  resetForm()
  emit('cancel')
}

const resetForm = () => {
  password.value = ''
  errorMessage.value = ''
  remember.value = false
}
</script>

<style scoped>
.dialog-overlay {
  position: fixed;
  top: 0;
  left: 0;
  right: 0;
  bottom: 0;
  background: rgba(0, 0, 0, 0.5);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 1000;
}

.dialog-container {
  position: relative;
  background: var(--vscode-editor-background, #1e1e1e);
  border: 1px solid var(--vscode-panelBorder, #464647);
  border-radius: 6px;
  width: 90%;
  max-width: 400px;
  box-shadow: 0 4px 16px rgba(0, 0, 0, 0.3);
  overflow: hidden;
  display: flex;
  flex-direction: column;
}

.dialog-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 16px;
  border-bottom: 1px solid var(--vscode-panelBorder, #464647);
}

.dialog-header h2 {
  margin: 0;
  font-size: 16px;
  color: var(--vscode-foreground, #e0e0e0);
}

.close-btn {
  background: none;
  border: none;
  font-size: 24px;
  color: var(--vscode-foreground, #e0e0e0);
  cursor: pointer;
  padding: 0;
  width: 24px;
  height: 24px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.close-btn:hover {
  color: var(--vscode-textLink-foreground, #569cd6);
}

.dialog-body {
  padding: 16px;
  flex: 1;
  overflow-y: auto;
  max-height: 400px;
}

.description {
  margin: 0 0 16px 0;
  font-size: 13px;
  color: var(--vscode-descriptionForeground, #a0a0a0);
  line-height: 1.5;
}

.form-group {
  margin-bottom: 12px;
}

.form-group label {
  display: block;
  margin-bottom: 6px;
  font-size: 12px;
  font-weight: 500;
  color: var(--vscode-foreground, #e0e0e0);
}

.form-group input {
  width: 100%;
  padding: 8px;
  border: 1px solid var(--vscode-inputBorder, #464647);
  background: var(--vscode-input-background, #3c3c3c);
  color: var(--vscode-foreground, #e0e0e0);
  border-radius: 4px;
  font-size: 13px;
  box-sizing: border-box;
}

.form-group input:focus {
  outline: none;
  border-color: var(--vscode-focusBorder, #569cd6);
}

.error-msg {
  margin-top: 4px;
  font-size: 12px;
  color: #f44747;
}

.remember-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 4px;
  font-size: 12px;
  color: var(--vscode-foreground, #e0e0e0);
  cursor: pointer;
}

.remember-row input {
  width: auto;
  margin: 0;
  cursor: pointer;
}

.dialog-footer {
  display: flex;
  gap: 8px;
  padding: 12px 16px;
  border-top: 1px solid var(--vscode-panelBorder, #464647);
  justify-content: flex-end;
}

.btn {
  padding: 6px 12px;
  border: 1px solid var(--vscode-buttonBorder, transparent);
  border-radius: 4px;
  font-size: 13px;
  cursor: pointer;
  transition: all 0.2s ease;
  font-weight: 500;
}

.btn-primary {
  background: var(--vscode-button-background, #0e639c);
  color: var(--vscode-button-foreground, #ffffff);
}

.btn-primary:hover:not(.disabled) {
  background: var(--vscode-button-hoverBackground, #1177bb);
}

.btn-primary.disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.btn-secondary {
  background: var(--vscode-button-secondaryBackground, #3e3e42);
  color: var(--vscode-button-secondaryForeground, #cccccc);
}

.btn-secondary:hover {
  background: var(--vscode-button-secondaryHoverBackground, #45494b);
}

.loading-overlay {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  bottom: 0;
  background: rgba(0, 0, 0, 0.6);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  z-index: 10;
}

.spinner {
  width: 32px;
  height: 32px;
  border: 3px solid rgba(255, 255, 255, 0.2);
  border-top-color: #ffffff;
  border-radius: 50%;
  animation: spin 0.8s linear infinite;
  margin-bottom: 12px;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

.loading-overlay p {
  color: #ffffff;
  font-size: 13px;
}
</style>
