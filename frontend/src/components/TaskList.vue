<script setup lang="ts">
import { computed, ref } from 'vue'
import draggable from 'vuedraggable'
import QuickAdd from './QuickAdd.vue'
import TaskRow from './TaskRow.vue'
import { fields, tasks as store } from '../stores'
import { STATUS_LABELS, type Status, type Task } from '../types'

const props = defineProps<{ status: Status; tasks: Task[]; selectedId: string | null }>()
const emit = defineEmits<{
  select: [id: string]
  quickAdd: [title: string]
  reorder: [id: string, afterId: string | null, beforeId: string | null]
}>()

const quickAdd = ref<InstanceType<typeof QuickAdd> | null>(null)
const pendingIds = computed(() => new Set(store.state.ops.map((o) => o.taskId)))

// Priority comes first in every list, so a drag can only reorder a task
// among others of the same priority; changing priority is a separate act.
function canMove(e: { draggedContext: { element: Task }; relatedContext: { element?: Task; list: Task[] } }) {
  if (e.relatedContext.list !== props.tasks) return true
  return !e.relatedContext.element || e.relatedContext.element.priority === e.draggedContext.element.priority
}

function onChange(e: { moved?: { element: Task; newIndex: number } }) {
  if (!e.moved) return
  const { element, newIndex } = e.moved
  const after = props.tasks[newIndex - 1]
  const before = props.tasks[newIndex + 1]
  emit(
    'reorder',
    element.id,
    after?.priority === element.priority ? after.id : null,
    before?.priority === element.priority ? before.id : null,
  )
}

defineExpose({ focusQuickAdd: () => quickAdd.value?.focus() })
</script>

<template>
  <section class="list">
    <header class="list-header">
      <h2>{{ STATUS_LABELS[status] }}</h2>
      <span class="muted">{{ tasks.length }}</span>
    </header>
    <QuickAdd
      v-if="status !== 'done'"
      ref="quickAdd"
      :placeholder="status === 'inbox' ? 'Capture something…' : `Add to ${STATUS_LABELS[status]}…`"
      @submit="(t) => emit('quickAdd', t)"
    />
    <p v-if="!tasks.length" class="empty">Nothing here.</p>
    <draggable
      :list="tasks"
      item-key="id"
      :group="{ name: 'tasks', pull: true, put: false }"
      tag="ul"
      class="rows"
      ghost-class="ghost"
      chosen-class="chosen"
      :force-fallback="true"
      :fallback-tolerance="4"
      :delay="250"
      :delay-on-touch-only="true"
      :move="canMove"
      @change="onChange"
    >
      <template #item="{ element }">
        <TaskRow
          :task="element"
          :selected="element.id === selectedId"
          :pending="pendingIds.has(element.id)"
          :field-defs="fields.state.defs"
          @select="emit('select', element.id)"
        />
      </template>
    </draggable>
  </section>
</template>
