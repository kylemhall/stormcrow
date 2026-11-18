<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref } from 'vue'
import NavRail from './components/NavRail.vue'
import TabBar from './components/TabBar.vue'
import TaskList from './components/TaskList.vue'
import TaskEditor from './components/TaskEditor.vue'
import Notice from './components/Notice.vue'
import SendDialog from './components/SendDialog.vue'
import SignIn from './views/SignIn.vue'
import SentView from './views/SentView.vue'
import SettingsView from './views/SettingsView.vue'
import { session, tasks } from './stores'
import { installShortcuts } from './lib/shortcuts'
import { errorMessage, notify } from './lib/notices'
import { PRIORITIES, isStatus, priorityRank, type Status } from './types'
import type { View } from './composables/useTasks'

const state = tasks.state
const currentStatus = computed(() => (isStatus(state.view) ? state.view : null))
const list = ref<InstanceType<typeof TaskList> | null>(null)
const editor = ref<InstanceType<typeof TaskEditor> | null>(null)
const sendOpen = ref(false)

// On a phone only one pane fits: the list, or the task that is open
const narrowQuery = window.matchMedia('(max-width: 760px)')
const narrow = ref(narrowQuery.matches)
const onNarrowChange = (e: MediaQueryListEvent) => (narrow.value = e.matches)
const showEditor = computed(() => !narrow.value || !!state.draft)
const showList = computed(() => !narrow.value || !state.draft)

const usable = computed(() => session.state.status === 'signed-in' || session.state.status === 'offline')

function setView(v: View) {
  if (narrow.value) tasks.select(null)
  tasks.setView(v)
}

function moveSelected(status: Status) {
  if (state.draft) tasks.move(state.draft.id, status)
}

function shiftPriority(delta: number) {
  if (!state.draft) return
  const next = PRIORITIES[priorityRank(state.draft.priority) + delta]
  if (next) tasks.setPriority(next)
}

async function onQuickAdd(title: string) {
  if (!currentStatus.value) return
  try {
    await tasks.create(title, currentStatus.value)
  } catch (e) {
    notify(errorMessage(e), 'error')
  }
}

const cleanups: (() => void)[] = []
onMounted(() => {
  narrowQuery.addEventListener('change', onNarrowChange)
  cleanups.push(() => narrowQuery.removeEventListener('change', onNarrowChange))
  cleanups.push(tasks.init())
  cleanups.push(
    installShortcuts(
      {
        n: () => list.value?.focusQuickAdd(),
        '/': () => list.value?.focusQuickAdd(),
        j: () => tasks.selectRelative(1),
        arrowdown: () => tasks.selectRelative(1),
        k: () => tasks.selectRelative(-1),
        arrowup: () => tasks.selectRelative(-1),
        enter: () => editor.value?.focusTitle(),
        escape: () => {
          const active = document.activeElement as HTMLElement | null
          if (active && active !== document.body) active.blur()
          else if (sendOpen.value) sendOpen.value = false
          else if (narrow.value) tasks.select(null)
        },
        '1': () => moveSelected('inbox'),
        i: () => moveSelected('inbox'),
        '2': () => moveSelected('backlog'),
        b: () => moveSelected('backlog'),
        '3': () => moveSelected('focus'),
        f: () => moveSelected('focus'),
        '4': () => moveSelected('done'),
        d: () => moveSelected('done'),
        '+': () => shiftPriority(1),
        '=': () => shiftPriority(1),
        '-': () => shiftPriority(-1),
        e: () => editor.value?.toggleMode(),
        'mod+enter': () => tasks.saveDraftNow(),
        delete: () => editor.value?.requestDelete(),
        backspace: () => editor.value?.requestDelete(),
        'mod+,': () => setView('settings'),
      },
      { allowWhileTyping: ['escape', 'mod+enter'] },
    ),
  )
})
onUnmounted(() => cleanups.forEach((f) => f()))
</script>

<template>
  <div v-if="session.state.status === 'loading'" class="splash"><span class="muted">Stormcrow</span></div>
  <SignIn v-else-if="!usable" />
  <div v-else class="app" :class="{ narrow }">
    <NavRail
      v-if="!narrow"
      :view="state.view"
      :counts="tasks.counts.value"
      @select="setView"
      @drop="(t, s) => tasks.move(t.id, s)"
      @send="sendOpen = true"
    />
    <template v-if="currentStatus">
      <TaskList
        v-if="showList"
        ref="list"
        :status="currentStatus"
        :tasks="tasks.lists.value[currentStatus]"
        :selected-id="state.selectedId"
        @select="(id) => tasks.select(id)"
        @quick-add="onQuickAdd"
        @reorder="(id, after, before) => tasks.move(id, currentStatus!, after, before)"
      />
      <TaskEditor
        v-if="showEditor"
        ref="editor"
        :draft="state.draft"
        :save-state="tasks.saveState.value"
        :save-error="state.saveError"
        :disk-changed="tasks.diskChanged.value"
        :load-error="state.loadError"
        :narrow="narrow"
        @patch="(p) => tasks.patch(p)"
        @priority="(p) => tasks.setPriority(p)"
        @move="(s) => moveSelected(s)"
        @remove="() => state.draft && tasks.remove(state.draft.id)"
        @reload="tasks.reloadDraftFromDisk"
        @keep-mine="tasks.keepMine"
        @close="tasks.select(null)"
      />
    </template>
    <SentView v-else-if="state.view === 'sent'" />
    <SettingsView v-else />
    <TabBar v-if="narrow && showList" :view="state.view" :counts="tasks.counts.value" @select="setView" @send="sendOpen = true" />
    <SendDialog v-if="sendOpen" @close="sendOpen = false" />
  </div>
  <Notice />
</template>
