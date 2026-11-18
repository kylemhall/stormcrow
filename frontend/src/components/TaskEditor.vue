<script setup lang="ts">
import { ref, watch } from 'vue'
import FieldsSection from './FieldsSection.vue'
import MarkdownEditor from './MarkdownEditor.vue'
import SaveIndicator from './SaveIndicator.vue'
import { fields, session } from '../stores'
import { PRIORITIES, STATUSES, STATUS_LABELS, type FieldValue, type Priority, type Status, type Task, type TaskChanges } from '../types'
import type { SaveState } from '../composables/useTasks'
import type { DiskChange } from '../lib/merge'

const props = defineProps<{
  draft: Task | null
  saveState: SaveState
  saveError: string
  diskChanged: DiskChange
  loadError: string
  narrow: boolean
}>()
const emit = defineEmits<{
  patch: [p: TaskChanges]
  priority: [p: Priority]
  move: [status: Status]
  remove: []
  reload: []
  keepMine: []
  close: []
}>()

const titleInput = ref<HTMLInputElement | null>(null)
const editor = ref<InstanceType<typeof MarkdownEditor> | null>(null)
const confirmingDelete = ref(false)

watch(
  () => props.draft?.id,
  () => {
    confirmingDelete.value = false
  },
)

function setFields(key: string, values: FieldValue[]) {
  emit('patch', { fields: { ...(props.draft?.fields ?? {}), [key]: values } })
}

// Delete is two presses so a stray keystroke can't lose a task.
function requestDelete() {
  if (!props.draft) return
  if (confirmingDelete.value) {
    confirmingDelete.value = false
    emit('remove')
  } else {
    confirmingDelete.value = true
  }
}

function since(iso: string | null | undefined): string {
  return iso ? new Date(iso).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }) : ''
}

defineExpose({
  focusTitle: () => titleInput.value?.focus(),
  toggleMode: () => editor.value?.toggleMode(),
  requestDelete,
})
</script>

<template>
  <section v-if="draft" class="editor">
    <header class="editor-header">
      <div class="editor-top">
        <button v-if="narrow" class="subtle back" @click="emit('close')">‹ {{ STATUS_LABELS[draft.status] }}</button>
        <input
          ref="titleInput"
          class="title-input"
          :value="draft.title"
          placeholder="Title"
          @input="emit('patch', { title: ($event.target as HTMLInputElement).value })"
        />
      </div>
      <div class="status-bar">
        <button
          v-for="s in STATUSES"
          :key="s"
          class="status-btn"
          :class="{ active: draft.status === s }"
          :disabled="draft.status === s"
          @click="emit('move', s)"
        >
          {{ STATUS_LABELS[s] }}
        </button>
      </div>
      <div class="priority-bar" role="radiogroup" aria-label="Priority">
        <button
          v-for="p in PRIORITIES"
          :key="p"
          role="radio"
          class="priority-btn"
          :class="[`p-${p}`, { active: draft.priority === p }]"
          :aria-checked="draft.priority === p"
          @click="emit('priority', p)"
        >
          {{ session.state.priorityLabels[p] }}
        </button>
      </div>
    </header>

    <p v-if="draft.submitted_by" class="muted small">
      Sent by {{ draft.submitted_by.name }} on {{ since(draft.submitted_at) }}. They can see which list it is on, but not your edits.
    </p>

    <div v-if="diskChanged" class="banner warn">
      <span v-if="diskChanged === 'modified'">This task was changed elsewhere while you were editing it.</span>
      <span v-else>This task was deleted elsewhere while you were editing it.</span>
      <button @click="emit('reload')">{{ diskChanged === 'modified' ? 'Reload' : 'Discard my edits' }}</button>
      <button @click="emit('keepMine')">{{ diskChanged === 'modified' ? 'Keep mine' : 'Restore as a new task' }}</button>
    </div>

    <FieldsSection :defs="fields.state.defs" :values="draft.fields ?? {}" @update="setFields" />

    <MarkdownEditor ref="editor" :model-value="draft.body" @update:model-value="(v) => emit('patch', { body: v })" />

    <footer class="editor-footer">
      <SaveIndicator :state="saveState" :error="saveError" />
      <span class="spacer"></span>
      <template v-if="confirmingDelete">
        <span>Delete this task?</span>
        <button class="danger small" @click="requestDelete">Delete</button>
        <button class="small" @click="confirmingDelete = false">Cancel</button>
      </template>
      <button v-else class="subtle small" @click="requestDelete">Delete…</button>
    </footer>
  </section>
  <section v-else class="editor empty-editor">
    <p v-if="loadError" class="banner warn">{{ loadError }}</p>
    <p v-else class="muted">Select a task, or press <kbd>n</kbd> to capture one.</p>
  </section>
</template>
