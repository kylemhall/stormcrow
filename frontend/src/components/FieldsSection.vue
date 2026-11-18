<script setup lang="ts">
import TextField from './TextField.vue'
import LinkField from './LinkField.vue'
import type { FieldDef, FieldValue } from '../types'

defineProps<{ defs: FieldDef[]; values: { [key: string]: FieldValue[] | null | undefined } }>()
const emit = defineEmits<{ update: [key: string, values: FieldValue[]] }>()
</script>

<template>
  <div v-if="defs.length" class="fields">
    <div v-for="d in defs" :key="d.key" class="field">
      <label class="field-label">{{ d.label || d.key }}</label>
      <LinkField v-if="d.type === 'link'" :def="d" :values="values[d.key] ?? []" @update="(v) => emit('update', d.key, v)" />
      <TextField v-else :def="d" :values="values[d.key] ?? []" @update="(v) => emit('update', d.key, v)" />
    </div>
  </div>
</template>
