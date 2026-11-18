<script setup lang="ts">
import { dismiss, notices } from '../lib/notices'
</script>

<template>
  <div class="notices">
    <div v-for="n in notices" :key="n.id" class="notice" :class="n.kind" @click="dismiss(n.id)">{{ n.text }}</div>
  </div>
</template>
