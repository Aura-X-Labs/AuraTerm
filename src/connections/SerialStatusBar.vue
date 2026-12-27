<script setup lang="ts">
import { computed } from "vue";
import { t } from "../i18n";
import { COMMON_BAUD_RATES, formatSerialFrame, formatSerialParams } from "./serialTransport";
import type { SerialConfig, SerialStatus } from "../types";

const props = defineProps<{ config: SerialConfig; status: SerialStatus | null }>();
const emit = defineEmits<{
  "change-baud": [baudRate: number];
  "send-break": [];
}>();

function changeBaud(event: Event) {
  const rate = Number((event.target as HTMLSelectElement).value);
  if (Number.isInteger(rate) && rate > 0) emit("change-baud", rate);
}

// A negotiated rate outside the preset list must stay selectable.
const serialBaudOptions = computed(() => {
  const rates = new Set(COMMON_BAUD_RATES);
  if (props.status) rates.add(props.status.effective.baudRate);
  return [...rates].sort((a, b) => a - b);
});

const effective = computed(() => props.status ? formatSerialParams(props.status.effective) : "");
const requested = computed(() => props.status ? formatSerialParams(props.status.requested) : "");
const serialParamsClamped = computed(() => effective.value !== requested.value);
const serialParamsTitle = computed(() => serialParamsClamped.value
  ? t("serial.paramsClamped", { effective: effective.value, requested: requested.value })
  : effective.value);

const serialModemPills = computed(() => {
  const modem = props.status?.modem;
  if (!modem) {
    return [];
  }
  return [
    { name: "CTS", on: modem.cts },
    { name: "DSR", on: modem.dsr },
    { name: "CD", on: modem.cd },
    { name: "RI", on: modem.ri },
  ];
});

/** Framing and parity errors are the most direct evidence of a wrong baud rate,
 *  which is exactly what a person staring at garbage needs told. */
const serialLineErrorText = computed(() => {
  const errors = props.status?.lineErrors;
  if (!errors) {
    return "";
  }
  const names: string[] = [];
  if (errors.framing) {
    names.push(t("serial.errFraming"));
  }
  if (errors.parity) {
    names.push(t("serial.errParity"));
  }
  if (errors.overrun) {
    names.push(t("serial.errOverrun"));
  }
  if (errors.breakDetected) {
    names.push(t("serial.errBreak"));
  }
  return names.join(" · ");
});
</script>

<template>
  <template v-if="status">
    <select
      v-if="status.controllable"
      class="terminal-status-baud"
      :value="String(status.effective.baudRate)"
      :title="$t('serial.changeBaudRate')"
      :aria-label="$t('serial.changeBaudRate')"
      @change="changeBaud"
    >
      <option v-for="rate in serialBaudOptions" :key="rate" :value="String(rate)">{{ rate }}</option>
    </select>
    <span v-else class="terminal-status-pill">{{ status.effective.baudRate }}</span>

    <span
      class="terminal-status-frame"
      :class="{ clamped: serialParamsClamped }"
      :title="serialParamsTitle"
    >{{ formatSerialFrame(status.effective) }}</span>

    <span class="terminal-status-modem" :title="$t('serial.modemLines')">
      <span
        v-for="pill in serialModemPills"
        :key="pill.name"
        class="terminal-status-modem-pill"
        :class="{ on: pill.on }"
      >{{ pill.name }}</span>
    </span>

    <span
      v-if="serialLineErrorText"
      class="terminal-status-lineerror"
      :title="`${serialLineErrorText} — ${$t('serial.lineErrorHint')}`"
    >⚠ {{ serialLineErrorText }}</span>

    <button
      v-if="status.controllable"
      type="button"
      class="terminal-status-break"
      :title="$t('serial.cmdBreakHint')"
      @click="emit('send-break')"
    >BREAK</button>
  </template>

  <template v-else>
    <span class="terminal-status-pill">{{ config.baudRate }} baud</span>
    <span class="terminal-status-pill">{{ formatSerialFrame(config) }}</span>
    <span class="terminal-status-pill">{{ config.flowControl }}</span>
  </template>
</template>
