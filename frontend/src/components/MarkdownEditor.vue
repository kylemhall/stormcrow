<script setup lang="ts">
import { ref } from 'vue'
import MarkdownView from './MarkdownView.vue'

type Mode = 'edit' | 'split' | 'preview'
const MODES: Mode[] = ['edit', 'split', 'preview']

defineProps<{ modelValue: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

function loadMode(): Mode {
  try {
    const m = localStorage.getItem('stormcrow.mdMode') as Mode | null
    return m && MODES.includes(m) ? m : 'split'
  } catch {
    return 'split'
  }
}

const mode = ref<Mode>(loadMode())
const textarea = ref<HTMLTextAreaElement | null>(null)

function setMode(m: Mode) {
  mode.value = m
  try {
    localStorage.setItem('stormcrow.mdMode', m)
  } catch {
    // private windows and the like
  }
}
function toggleMode() {
  setMode(MODES[(MODES.indexOf(mode.value) + 1) % MODES.length])
}

defineExpose({ toggleMode, focus: () => textarea.value?.focus() })
</script>

<template>
  <div class="md-editor" :class="mode">
    <div class="md-toolbar">
      <button v-for="m in MODES" :key="m" :class="{ active: mode === m }" @click="setMode(m)">{{ m }}</button>
      <span class="muted small">Markdown. Links open in your browser. <kbd>e</kbd> switches view.</span>
    </div>
    <div class="md-panes">
      <textarea
        v-if="mode !== 'preview'"
        ref="textarea"
        :value="modelValue"
        placeholder="Notes, links, next steps…"
        @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)"
      ></textarea>
      <MarkdownView v-if="mode !== 'edit'" :source="modelValue" />
    </div>
  </div>
</template>
