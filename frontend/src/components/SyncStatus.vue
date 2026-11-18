<script setup lang="ts">
import { computed } from 'vue'
import { tasks } from '../stores'

const text = computed(() => {
  const pending = tasks.pendingCount.value
  const changes = pending === 1 ? '1 change' : `${pending} changes`
  if (!tasks.state.online) return pending ? `Offline. ${changes} saved on this device.` : 'Offline'
  return pending ? `Syncing ${changes}…` : ''
})
</script>

<template>
  <div v-if="text" class="sync-status" :class="{ offline: !tasks.state.online }" role="status">{{ text }}</div>
</template>
