<script setup lang="ts">
import { ref } from 'vue'
import { NetworkError } from '../../lib/api'
import { errorMessage, notify } from '../../lib/notices'
import { session, tasks } from '../../stores'

const confirming = ref(false)

async function signOut() {
  if (tasks.pendingCount.value && !confirming.value) {
    confirming.value = true
    return
  }
  try {
    await session.signOut()
    location.replace('/')
  } catch (e) {
    notify(e instanceof NetworkError ? "You're offline. Sign out once you're back online." : errorMessage(e), 'error')
  }
}
</script>

<template>
  <div class="settings-block">
    <h3>Account</h3>
    <p v-if="session.state.me">
      Signed in as <strong>{{ session.state.me.name }}</strong> <span class="muted">({{ session.state.me.email }})</span>
    </p>
    <p v-else class="muted">Offline. Showing the lists saved on this device.</p>
    <p class="muted small">Signing out also deletes the copy of your lists kept on this device.</p>
    <div class="row-inline">
      <template v-if="confirming">
        <span>{{ tasks.pendingCount.value }} changes haven't synced yet and will be lost.</span>
        <button class="danger" @click="signOut">Sign out anyway</button>
        <button @click="confirming = false">Cancel</button>
      </template>
      <button v-else :disabled="!session.state.me" @click="signOut">Sign out</button>
    </div>
  </div>
</template>
