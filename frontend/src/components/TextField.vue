<script setup lang="ts">
import type { FieldDef, FieldValue } from '../types'

const props = defineProps<{ def: FieldDef; values: FieldValue[] }>()
const emit = defineEmits<{ update: [values: FieldValue[]] }>()

function setAt(i: number, text: string) {
  const next = props.values.map((v) => ({ ...v }))
  next[i] = { ...(next[i] ?? {}), text }
  emit('update', next)
}
function add() {
  emit('update', [...props.values, { text: '' }])
}
function removeAt(i: number) {
  emit('update', props.values.filter((_, j) => j !== i))
}
</script>

<template>
  <div class="field-values">
    <template v-if="def.repeatable">
      <div v-for="(v, i) in values" :key="i" class="value-row">
        <input :value="v.text ?? ''" @input="setAt(i, ($event.target as HTMLInputElement).value)" />
        <button class="icon" title="Remove" @click="removeAt(i)">×</button>
      </div>
      <div><button class="subtle small" @click="add">+ Add</button></div>
    </template>
    <input v-else :value="values[0]?.text ?? ''" @input="setAt(0, ($event.target as HTMLInputElement).value)" />
  </div>
</template>
