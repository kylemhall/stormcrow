<script setup lang="ts">
import { computed } from 'vue'
import { session } from '../stores'
import type { FieldDef, Task } from '../types'

const props = defineProps<{ task: Task; selected: boolean; pending: boolean; fieldDefs: FieldDef[] }>()
const emit = defineEmits<{ select: [] }>()

const chips = computed(() => {
  const out: { label: string; text: string }[] = []
  for (const d of props.fieldDefs) {
    for (const v of props.task.fields?.[d.key] ?? []) {
      const text = v.label || v.url || v.text || ''
      if (text) out.push({ label: d.label ?? d.key, text })
    }
  }
  return out.slice(0, 4)
})
</script>

<template>
  <li class="row" :class="{ selected }" @click="emit('select')">
    <div class="row-title">
      <span v-if="task.priority !== 'whenever'" class="priority" :class="`p-${task.priority}`">
        {{ session.state.priorityLabels[task.priority] }}
      </span>
      <span class="row-text">{{ task.title }}</span>
      <span v-if="pending" class="pending-dot" title="Not synced yet"></span>
    </div>
    <div v-if="task.submitted_by || chips.length" class="row-chips">
      <span v-if="task.submitted_by" class="chip from" :title="task.submitted_by.email">from {{ task.submitted_by.name }}</span>
      <span v-for="(c, i) in chips" :key="i" class="chip" :title="c.label">{{ c.text }}</span>
    </div>
  </li>
</template>
