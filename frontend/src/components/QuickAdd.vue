<script setup lang="ts">
import { ref } from 'vue'

defineProps<{ placeholder?: string }>()
const emit = defineEmits<{ submit: [title: string] }>()

const text = ref('')
const input = ref<HTMLInputElement | null>(null)

function submit() {
  const title = text.value.trim()
  if (!title) return
  emit('submit', title)
  text.value = ''
}

defineExpose({ focus: () => input.value?.focus() })
</script>

<template>
  <form class="quick-add" @submit.prevent="submit">
    <input ref="input" v-model="text" :placeholder="placeholder ?? 'Add a task…'" autocomplete="off" />
  </form>
</template>
