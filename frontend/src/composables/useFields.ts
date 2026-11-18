import { reactive } from 'vue'
import { ApiError, type Api } from '../lib/api'
import type { Cache } from '../lib/cache'
import { errorMessage } from '../lib/notices'
import type { FieldDef } from '../types'

export function createFieldsStore(api: Api, cache: Cache) {
  const state = reactive({ defs: [] as FieldDef[], version: 0, loaded: false, error: '' })

  function useCached(defs: FieldDef[] | null) {
    if (defs && !state.loaded) state.defs = defs
  }

  async function load() {
    try {
      const result = await api.getFields()
      state.defs = result.fields
      state.version = result.version
      state.error = ''
      state.loaded = true
      await cache.setFieldDefs(result.fields)
    } catch (e) {
      state.error = errorMessage(e)
    }
  }

  async function save(defs: FieldDef[]) {
    try {
      const result = await api.putFields({ version: state.version, fields: defs })
      state.defs = result.fields
      state.version = result.version
      await cache.setFieldDefs(result.fields)
    } catch (e) {
      // Saved from another device in the meantime; show those so the user can redo the edit
      if (e instanceof ApiError && e.status === 409) await load()
      throw e
    }
  }

  function resolveLink(key: string, url: string) {
    return api.resolve(key, url)
  }

  return { state, useCached, load, save, resolveLink }
}

export type FieldsStore = ReturnType<typeof createFieldsStore>
