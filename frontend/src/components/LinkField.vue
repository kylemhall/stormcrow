<script setup lang="ts">
import { ref } from 'vue'
import type { FieldDef, FieldValue } from '../types'
import { fields } from '../stores'
import { isExternalHref } from '../lib/markdown'
import { errorMessage, notify } from '../lib/notices'

const props = defineProps<{ def: FieldDef; values: FieldValue[] }>()
const emit = defineEmits<{ update: [values: FieldValue[]] }>()

const resolving = ref<Record<number, boolean>>({})

function setAt(i: number, p: Partial<FieldValue>) {
  const next = props.values.map((v) => ({ ...v }))
  next[i] = { ...(next[i] ?? {}), ...p }
  emit('update', next)
}
function add() {
  emit('update', [...props.values, { url: '', label: '' }])
}
function removeAt(i: number) {
  emit('update', props.values.filter((_, j) => j !== i))
}

// A pasted or edited URL gets a label from the server unless one is already there.
async function commitUrl(i: number, raw: string) {
  const url = raw.trim()
  const current = props.values[i]
  if (current?.url === url && current?.label) return
  setAt(i, { url })
  if (!/^https?:\/\//i.test(url)) return
  resolving.value[i] = true
  try {
    const res = await fields.resolveLink(props.def.key, url)
    setAt(i, { url: res.value.url || url, label: res.value.label || url })
    if (res.error) notify(`${props.def.label}: ${res.error}`, 'error')
  } catch (e) {
    // Offline or failing: keep the link with its URL as the label
    setAt(i, { url, label: url })
    if (navigator.onLine) notify(errorMessage(e), 'error')
  } finally {
    resolving.value[i] = false
  }
}

function onPaste(i: number, ev: ClipboardEvent) {
  const input = ev.target as HTMLInputElement
  setTimeout(() => void commitUrl(i, input.value), 0)
}
</script>

<template>
  <div class="field-values">
    <div v-for="(v, i) in values" :key="i" class="value-row link-row">
      <input
        class="url"
        :value="v.url ?? ''"
        placeholder="Paste a link"
        @change="commitUrl(i, ($event.target as HTMLInputElement).value)"
        @paste="onPaste(i, $event)"
      />
      <input
        class="label"
        :value="v.label ?? ''"
        :placeholder="resolving[i] ? 'Resolving…' : 'Label'"
        @input="setAt(i, { label: ($event.target as HTMLInputElement).value })"
      />
      <a v-if="isExternalHref(v.url)" :href="v.url" class="open" title="Open in your browser">↗</a>
      <button class="icon" title="Remove" @click="removeAt(i)">×</button>
    </div>
    <div v-if="def.repeatable || !values.length"><button class="subtle small" @click="add">+ Add</button></div>
  </div>
</template>
