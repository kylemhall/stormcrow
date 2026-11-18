<script setup lang="ts">
import { onMounted, ref } from 'vue'
import MarkdownView from '../components/MarkdownView.vue'
import { api } from '../lib/api'
import { errorMessage } from '../lib/notices'
import { session } from '../stores'
import { STATUS_LABELS, type SentItem } from '../types'

const items = ref<SentItem[]>([])
const error = ref('')
const loaded = ref(false)
const open = ref<string | null>(null)

async function load() {
  try {
    items.value = await api.sent()
    error.value = ''
  } catch (e) {
    error.value = errorMessage(e)
  }
  loaded.value = true
}

function when(iso: string): string {
  return new Date(iso).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' })
}

onMounted(load)
</script>

<template>
  <section class="sent">
    <header class="list-header">
      <h2>Sent</h2>
      <button class="subtle small" @click="load">Refresh</button>
    </header>
    <p class="muted small sent-intro">What you've sent to other people, and which list each item is on now.</p>
    <p v-if="error" class="banner warn">{{ error }}</p>
    <p v-else-if="loaded && !items.length" class="empty">You haven't sent anything yet.</p>
    <ul class="sent-items">
      <li v-for="item in items" :key="item.id" class="sent-item" @click="open = open === item.id ? null : item.id">
        <div class="sent-head">
          <span class="row-text">{{ item.title }}</span>
          <span v-if="item.removed_at" class="state removed">Removed by {{ item.recipient.name }}</span>
          <span v-else class="state" :class="`s-${item.status}`">{{ STATUS_LABELS[item.status] }}</span>
        </div>
        <div class="muted small">
          To {{ item.recipient.name }} · {{ session.state.priorityLabels[item.priority] }} · {{ when(item.created_at) }}
          <template v-if="!item.removed_at && item.status !== 'inbox'"> · moved {{ when(item.status_changed_at) }}</template>
        </div>
        <MarkdownView v-if="open === item.id && item.body" :source="item.body" class="sent-body" />
      </li>
    </ul>
  </section>
</template>
