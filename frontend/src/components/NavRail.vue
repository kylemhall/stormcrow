<script setup lang="ts">
import { ref } from 'vue'
import draggable from 'vuedraggable'
import SyncStatus from './SyncStatus.vue'
import { STATUSES, STATUS_LABELS, type Status, type Task } from '../types'
import type { View } from '../composables/useTasks'

defineProps<{ view: View; counts: Record<Status, number> }>()
const emit = defineEmits<{ select: [view: View]; drop: [task: Task, status: Status]; send: [] }>()

// Each rail entry is an empty sortable list so rows can be dropped on it.
const dummies = ref<Record<Status, Task[]>>({ inbox: [], backlog: [], focus: [], done: [] })

function onChange(status: Status, e: { added?: { element: Task } }) {
  if (e.added) {
    emit('drop', e.added.element, status)
    dummies.value[status] = []
  }
}
</script>

<template>
  <nav class="rail">
    <div class="rail-title">Stormcrow</div>
    <draggable
      v-for="s in STATUSES"
      :key="s"
      :list="dummies[s]"
      item-key="id"
      :group="{ name: 'tasks', pull: false, put: true }"
      tag="div"
      class="rail-item"
      :class="{ active: view === s }"
      @change="onChange(s, $event)"
      @click="emit('select', s)"
    >
      <template #header>
        <span class="rail-label">{{ STATUS_LABELS[s] }}</span>
        <span v-if="counts[s]" class="rail-count">{{ counts[s] }}</span>
      </template>
      <template #item><span></span></template>
    </draggable>
    <div class="rail-gap"></div>
    <button class="rail-item" :class="{ active: view === 'sent' }" @click="emit('select', 'sent')">
      <span class="rail-label">Sent</span>
    </button>
    <button class="rail-item" @click="emit('send')">
      <span class="rail-label">Send to someone…</span>
    </button>
    <div class="rail-spacer"></div>
    <SyncStatus />
    <button class="rail-item" :class="{ active: view === 'settings' }" @click="emit('select', 'settings')">
      <span class="rail-label">Settings</span>
    </button>
  </nav>
</template>
