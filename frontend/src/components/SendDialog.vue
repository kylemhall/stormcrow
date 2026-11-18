<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { api } from '../lib/api'
import { errorMessage, notify } from '../lib/notices'
import { session, tasks } from '../stores'
import { PRIORITIES, type Person, type Priority } from '../types'

const emit = defineEmits<{ close: [] }>()

const people = ref<Person[]>([])
const loadError = ref('')
const sending = ref(false)
const form = reactive({ recipient: '', title: '', body: '', priority: 'whenever' as Priority })
const offline = computed(() => !tasks.state.online)

onMounted(async () => {
  try {
    people.value = await api.people()
  } catch (e) {
    loadError.value = errorMessage(e)
  }
})

async function send() {
  if (!form.recipient || !form.title.trim()) return
  sending.value = true
  try {
    const item = await api.submit({ recipient_id: form.recipient, title: form.title, body: form.body, priority: form.priority })
    notify(`Sent to ${item.recipient.name}. You can follow it under Sent.`)
    emit('close')
  } catch (e) {
    notify(errorMessage(e), 'error')
  } finally {
    sending.value = false
  }
}
</script>

<template>
  <div class="dialog-backdrop" @click.self="emit('close')">
    <form class="dialog" aria-labelledby="send-title" @submit.prevent="send">
      <h2 id="send-title">Send to someone</h2>
      <p class="muted small">It lands in their Inbox. You'll see which list it's on under Sent, but nothing else they do with it.</p>
      <p v-if="offline" class="banner warn">You're offline. Sending needs a connection.</p>
      <p v-else-if="loadError" class="banner warn">{{ loadError }}</p>
      <label>
        To
        <select v-model="form.recipient" required>
          <option value="" disabled>Choose a person</option>
          <option v-for="p in people" :key="p.id" :value="p.id">{{ p.name }} ({{ p.email }})</option>
        </select>
      </label>
      <p v-if="!loadError && !people.length" class="muted small">People appear here once they have signed in to Stormcrow.</p>
      <label>
        What
        <input v-model="form.title" required maxlength="500" placeholder="A short title" />
      </label>
      <label>
        Details
        <textarea v-model="form.body" rows="4" placeholder="Optional. Markdown and links work."></textarea>
      </label>
      <fieldset class="priority-bar">
        <legend>Priority</legend>
        <label v-for="p in PRIORITIES" :key="p" class="priority-btn" :class="[`p-${p}`, { active: form.priority === p }]">
          <input v-model="form.priority" type="radio" name="priority" :value="p" />
          {{ session.state.priorityLabels[p] }}
        </label>
      </fieldset>
      <div class="row-inline dialog-actions">
        <button type="button" @click="emit('close')">Cancel</button>
        <button type="submit" class="primary" :disabled="sending || offline || !form.recipient || !form.title.trim()">
          {{ sending ? 'Sending…' : 'Send' }}
        </button>
      </div>
    </form>
  </div>
</template>
