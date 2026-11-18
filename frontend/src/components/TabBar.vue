<script setup lang="ts">
import { ref } from 'vue'
import SyncStatus from './SyncStatus.vue'
import { STATUSES, STATUS_LABELS, type Status } from '../types'
import type { View } from '../composables/useTasks'

defineProps<{ view: View; counts: Record<Status, number> }>()
const emit = defineEmits<{ select: [view: View]; send: [] }>()

const moreOpen = ref(false)

function pick(view: View) {
  moreOpen.value = false
  emit('select', view)
}
</script>

<template>
  <div class="tabbar-wrap">
    <div v-if="moreOpen" class="more-menu" role="menu">
      <SyncStatus />
      <button role="menuitem" @click="moreOpen = false; emit('send')">Send to someone…</button>
      <button role="menuitem" :class="{ active: view === 'sent' }" @click="pick('sent')">Sent</button>
      <button role="menuitem" :class="{ active: view === 'settings' }" @click="pick('settings')">Settings</button>
    </div>
    <nav class="tabbar">
      <button v-for="s in STATUSES" :key="s" class="tab" :class="{ active: view === s }" @click="pick(s)">
        <span class="tab-label">{{ STATUS_LABELS[s] }}</span>
        <span v-if="counts[s]" class="tab-count">{{ counts[s] }}</span>
      </button>
      <button class="tab" :class="{ active: view === 'sent' || view === 'settings' }" :aria-expanded="moreOpen" @click="moreOpen = !moreOpen">
        <span class="tab-label">More</span>
      </button>
    </nav>
  </div>
</template>
