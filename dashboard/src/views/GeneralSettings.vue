<script setup lang="ts">
/**
 * Settings → General (Admin-only): Web-managed runtime settings for core
 * `super.toml` fields. Effective precedence: Web override > super.toml >
 * default. Notify plugin settings live under Settings → Notifications.
 */
import { computed, onMounted, reactive, ref, watch } from 'vue'
import apiClient from '@/api/client'
import BasePagination from '@/components/BasePagination.vue'
import UiBadge from '@/components/ui/UiBadge.vue'
import UiButton from '@/components/ui/UiButton.vue'
import UiNotice from '@/components/ui/UiNotice.vue'
import UiSection from '@/components/ui/UiSection.vue'

type ApplyMode = 'immediate' | 'next_operation' | 'next_process'
type Value = string | number

interface SettingItem {
  key: string
  section: string
  field: string
  value: Value
  default: Value
  source: 'override' | 'file' | 'default'
  apply: ApplyMode
  label: string
  description: string
  min?: number
  max?: number
  allowed_values?: string[]
}

interface ReadOnlyItem {
  key: string
  value: string
  note: string
}

interface SettingsResponse {
  version: number
  config_file: string
  store_file: string
  settings: SettingItem[]
  read_only: ReadOnlyItem[]
}

const SECTION_LABELS: Record<string, string> = {
  logging: 'Logging',
  audit: 'Audit',
  server: 'Server',
  storage: 'Storage',
  child_logging: 'Child logging',
}

const APPLY_LABELS: Record<ApplyMode, string> = {
  immediate: 'Immediate',
  next_operation: 'Next maintenance pass',
  next_process: 'Next process start',
}

const loading = ref(true)
const saving = ref(false)
const response = ref<SettingsResponse | null>(null)
const filePage = ref(1)
const filePageSize = ref(10)
const pagedReadOnly = computed(() => {
  const rows = response.value?.read_only ?? []
  const start = (filePage.value - 1) * filePageSize.value
  return rows.slice(start, start + filePageSize.value)
})

watch([() => response.value?.read_only.length, filePageSize], () => {
  const total = response.value?.read_only.length ?? 0
  const max = Math.max(1, Math.ceil(total / filePageSize.value))
  if (filePage.value > max) filePage.value = max
})
const drafts = reactive<Record<string, string>>({})
const notice = ref<{ tone: 'info' | 'success' | 'warning' | 'danger'; text: string } | null>(null)

function apiError(error: any): string {
  const data = error?.response?.data
  if (Array.isArray(data?.errors) && data.errors.length) return data.errors.join('; ')
  return data?.message || data?.error || error?.message || 'Request failed'
}

function syncDrafts() {
  for (const item of response.value?.settings ?? []) {
    drafts[item.key] = String(item.value)
  }
}

async function load() {
  loading.value = true
  try {
    const res = await apiClient.get<SettingsResponse>('/api/v1/settings')
    response.value = res.data
    filePage.value = 1
    syncDrafts()
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    loading.value = false
  }
}

function isChanged(item: SettingItem): boolean {
  const draft = (drafts[item.key] ?? '').trim()
  return draft !== String(item.value)
}

const changedCount = computed(
  () => (response.value?.settings ?? []).filter(isChanged).length,
)

const groups = computed(() => {
  const sections = response.value?.settings ?? []
  const order = ['logging', 'audit', 'server', 'storage', 'child_logging']
  return order
    .map((section) => ({
      section,
      label: SECTION_LABELS[section] ?? section,
      items: sections.filter((s) => s.section === section),
    }))
    .filter((g) => g.items.length > 0)
})

function typedValue(item: SettingItem): Value | null {
  const raw = (drafts[item.key] ?? '').trim()
  if (item.allowed_values?.length) return raw
  if (typeof item.default === 'number') {
    if (!/^-?\d+$/.test(raw)) return null
    return Number(raw)
  }
  return raw
}

async function save() {
  if (!response.value || saving.value) return
  const values: Record<string, Value> = {}
  for (const item of response.value.settings) {
    if (!isChanged(item)) continue
    const value = typedValue(item)
    if (value === null) {
      notice.value = { tone: 'danger', text: `${item.label}: enter a whole number.` }
      return
    }
    values[item.key] = value
  }
  if (!Object.keys(values).length) return
  saving.value = true
  notice.value = null
  try {
    const res = await apiClient.put<SettingsResponse>('/api/v1/settings', { values })
    response.value = res.data
    syncDrafts()
    notice.value = { tone: 'success', text: 'Settings saved.' }
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    saving.value = false
  }
}

async function reset(item: SettingItem) {
  if (!response.value || saving.value) return
  saving.value = true
  notice.value = null
  try {
    const res = await apiClient.put<SettingsResponse>('/api/v1/settings', {
      values: { [item.key]: null },
    })
    response.value = res.data
    syncDrafts()
    notice.value = { tone: 'success', text: `${item.label} reset.` }
  } catch (error) {
    notice.value = { tone: 'danger', text: apiError(error) }
  } finally {
    saving.value = false
  }
}

function sourceBadge(item: SettingItem): { text: string; variant: 'info' | 'default' | 'warning' } {
  if (item.source === 'override') return { text: 'Web override', variant: 'info' }
  if (item.source === 'file') return { text: 'super.toml', variant: 'warning' }
  return { text: 'Default', variant: 'default' }
}

onMounted(() => {
  void load()
})
</script>

<template>
  <div class="page-stack">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-xl font-bold tracking-tight">General</h1>
        <p class="mt-1 text-sm text-muted-foreground">
          Runtime settings for this instance. Web overrides take precedence over
          <code class="text-xs">conf/super.toml</code> and built-in defaults.
        </p>
      </div>
      <UiButton :disabled="saving || changedCount === 0" @click="save">
        {{ saving ? 'Saving…' : changedCount ? `Save changes (${changedCount})` : 'Save changes' }}
      </UiButton>
    </div>

    <UiNotice v-if="notice" :tone="notice.tone">{{ notice.text }}</UiNotice>
    <UiNotice v-if="loading" tone="info">Loading settings…</UiNotice>

    <template v-if="response">
      <UiSection
        v-for="group in groups"
        :key="group.section"
        :title="group.label"
      >
        <div class="divide-y divide-border/40">
          <div
            v-for="item in group.items"
            :key="item.key"
            class="grid gap-3 py-4 first:pt-0 last:pb-0 sm:grid-cols-[minmax(0,1fr)_260px] sm:items-start sm:gap-6"
          >
            <div class="min-w-0">
              <div class="flex flex-wrap items-center gap-2">
                <span class="text-sm font-semibold tracking-tight">{{ item.label }}</span>
                <UiBadge :variant="sourceBadge(item).variant" size="sm">
                  {{ sourceBadge(item).text }}
                </UiBadge>
                <UiBadge size="sm">{{ APPLY_LABELS[item.apply] }}</UiBadge>
              </div>
              <p class="mt-1 text-sm text-muted-foreground">{{ item.description }}</p>
              <p class="mt-1.5 font-mono text-[11px] text-muted-foreground">
                {{ item.key }} · default {{ item.default }}
              </p>
            </div>

            <div class="flex items-start gap-2">
              <select
                v-if="item.allowed_values?.length"
                v-model="drafts[item.key]"
                class="field-control min-w-0 flex-1"
              >
                <option v-for="option in item.allowed_values" :key="option" :value="option">
                  {{ option }}
                </option>
              </select>
              <input
                v-else
                v-model="drafts[item.key]"
                :type="typeof item.default === 'number' ? 'number' : 'text'"
                :min="item.min"
                :max="item.max"
                class="field-control min-w-0 flex-1"
              />
              <UiButton
                v-if="item.source === 'override'"
                variant="ghost"
                size="sm"
                :disabled="saving"
                title="Remove the Web override and fall back to super.toml/default"
                @click="reset(item)"
              >
                Reset
              </UiButton>
            </div>
          </div>
        </div>
      </UiSection>

      <UiSection
        title="File-managed"
        description="Read-only values from conf/super.toml or the environment. Edit the file to change; secrets stay hidden."
      >
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-b border-border/40 text-xs text-muted-foreground">
                <th class="py-2 pr-4 font-medium">Key</th>
                <th class="py-2 pr-4 font-medium">Value</th>
                <th class="py-2 font-medium">Note</th>
              </tr>
            </thead>
            <tbody class="divide-y divide-border/30">
              <tr v-for="item in pagedReadOnly" :key="item.key">
                <td class="py-2.5 pr-4 align-top font-mono text-xs">{{ item.key }}</td>
                <td class="py-2.5 pr-4 align-top break-all font-mono text-xs">{{ item.value }}</td>
                <td class="py-2.5 align-top text-xs text-muted-foreground">{{ item.note }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <BasePagination
          v-model:page="filePage"
          v-model:page-size="filePageSize"
          :total="response.read_only.length"
          noun="settings"
          bare
          class="mt-3 border-t border-border/40 pt-3"
        />
      </UiSection>
    </template>
  </div>
</template>
