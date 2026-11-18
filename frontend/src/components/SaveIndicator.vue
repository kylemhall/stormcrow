<script setup lang="ts">
import { computed } from 'vue'
import type { SaveState } from '../composables/useTasks'

const props = defineProps<{ state: SaveState; error: string }>()
const text = computed(() => {
  switch (props.state) {
    case 'saving':
      return 'Saving…'
    case 'saved':
      return 'Saved'
    case 'queued':
      return 'Saved on this device. It will sync when you are back online.'
    case 'error':
      return `Save failed: ${props.error}`
    default:
      return ''
  }
})
</script>

<template>
  <span class="save" :class="state">{{ text }}</span>
</template>
