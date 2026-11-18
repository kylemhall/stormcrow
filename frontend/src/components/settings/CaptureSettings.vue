<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { api } from '../../lib/api'
import { errorMessage, notify } from '../../lib/notices'
import { session } from '../../stores'
import type { CreatedToken, TokenInfo } from '../../types'

const tokens = ref<TokenInfo[]>([])
const name = ref('Siri on my iPhone')
const created = ref<CreatedToken | null>(null)
const busy = ref(false)
const origin = location.origin

async function load() {
  try {
    tokens.value = await api.tokens()
  } catch (e) {
    notify(errorMessage(e), 'error')
  }
}

async function create() {
  busy.value = true
  try {
    created.value = await api.createToken(name.value)
    await load()
  } catch (e) {
    notify(errorMessage(e), 'error')
  } finally {
    busy.value = false
  }
}

async function revoke(token: TokenInfo) {
  try {
    await api.deleteToken(token.id)
    if (created.value?.id === token.id) created.value = null
    await load()
  } catch (e) {
    notify(errorMessage(e), 'error')
  }
}

async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text)
    notify('Copied')
  } catch {
    notify('Copy it by hand: select the text and copy', 'error')
  }
}

function when(iso: string | null | undefined): string {
  return iso ? new Date(iso).toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' }) : 'never'
}

onMounted(load)
</script>

<template>
  <div class="settings-block">
    <h3>Siri and capture tokens</h3>
    <p class="muted">
      Say “Hey Siri, Add to Stormcrow” on an iPhone, iPad, Apple Watch, HomePod or Mac, and what you say lands in your Inbox.
      Siri uses a capture token, which can only add to your Inbox and nothing else.
    </p>
    <ol class="steps">
      <li>Create a token below and copy it. It is shown only once.</li>
      <li v-if="session.state.me?.siri_shortcut_url">
        On your iPhone, <a :href="session.state.me.siri_shortcut_url">add the Siri Shortcut</a>.
      </li>
      <li v-else>Ask whoever runs Stormcrow for the Siri Shortcut link, or build it yourself from the README.</li>
      <li>When the Shortcut asks, enter the address <code>{{ origin }}</code> <button class="subtle small" @click="copy(origin)">Copy</button> and paste your token.</li>
      <li>Try it: “Hey Siri, Add to Stormcrow”.</li>
    </ol>

    <div v-if="created" class="banner token-once">
      <span>New token for <strong>{{ created.name }}</strong>:</span>
      <code class="token">{{ created.token }}</code>
      <button class="primary small" @click="copy(created.token)">Copy</button>
      <button class="subtle small" @click="created = null">Done</button>
    </div>

    <form class="row-inline" @submit.prevent="create">
      <input v-model="name" maxlength="100" placeholder="What it's for, like Siri on my iPhone" />
      <button class="primary" :disabled="busy || !name.trim()">Create token</button>
    </form>

    <table v-if="tokens.length" class="tokens">
      <thead><tr><th>Name</th><th>Starts with</th><th>Created</th><th>Last used</th><th></th></tr></thead>
      <tbody>
        <tr v-for="t in tokens" :key="t.id">
          <td>{{ t.name }}</td>
          <td><code>{{ t.prefix }}…</code></td>
          <td>{{ when(t.created_at) }}</td>
          <td>{{ when(t.last_used_at) }}</td>
          <td><button class="subtle small" @click="revoke(t)">Revoke</button></td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
