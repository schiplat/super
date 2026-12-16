<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { Search, X, FileText, Settings2 } from 'lucide-vue-next'
import { useProgramStore } from '@/stores/program'
import { useAuthStore } from '@/stores/auth'
import { useCapabilitiesStore } from '@/stores/capabilities'
import type { ProcessStatus } from '@/types'

interface ResultItem {
  key: string
  label: string
  meta?: string
  to: string
  kind: 'program' | 'page' | 'setting'
  status?: ProcessStatus
  flatIndex: number
}

interface ResultGroup {
  label: string
  items: ResultItem[]
  total: number
  hidden: number
}

const GROUP_LIMIT = 3
const RUNNING_STATUSES: ProcessStatus[] = ['Running', 'Healthy', 'Starting', 'Backoff', 'Stopping', 'Waiting']

const router = useRouter()
const store = useProgramStore()
const authStore = useAuthStore()
const caps = useCapabilitiesStore()

const rootEl = ref<HTMLElement | null>(null)
const inputEl = ref<HTMLInputElement | null>(null)
const query = ref('')
const open = ref(false)
const activeIndex = ref(0)

const pages = [
  { label: 'Overview', to: '/' },
  { label: 'Programs', to: '/programs' },
  { label: 'Stacks', to: '/stacks' },
  { label: 'Events', to: '/events' },
]

const settings = computed(() => {
  if (!authStore.isAdmin) return []
  const items = [
    { label: 'SSO', to: '/settings/sso' },
    { label: 'API Tokens', to: '/settings/tokens' },
    { label: 'Audit', to: '/settings/audit' },
    { label: 'Branding', to: '/settings/branding' },
  ]
  if (caps.notify) items.splice(1, 0, { label: 'Notifications', to: '/settings/notify' })
  return items
})

const groups = computed<ResultGroup[]>(() => {
  const q = query.value.trim().toLowerCase()
  if (!q) return []

  let flatIndex = 0
  const build = (label: string, items: ResultItem[]): ResultGroup | null => {
    if (!items.length) return null
    const shown = items.slice(0, GROUP_LIMIT).map(item => ({ ...item, flatIndex: flatIndex++ }))
    return { label, items: shown, total: items.length, hidden: items.length - shown.length }
  }

  const programItems: ResultItem[] = store.programs
    .filter(p => p.name.toLowerCase().includes(q) || p.id.toLowerCase().includes(q))
    .map(p => ({
      key: `program:${p.id}`,
      label: p.name || p.id.slice(0, 8),
      meta: p.status,
      to: `/programs/${p.id}`,
      kind: 'program' as const,
      status: p.status,
      flatIndex: 0,
    }))

  const pageItems: ResultItem[] = pages
    .filter(p => p.label.toLowerCase().includes(q) || p.to.toLowerCase().includes(q))
    .map(p => ({
      key: `page:${p.to}`,
      label: p.label,
      meta: p.to,
      to: p.to,
      kind: 'page' as const,
      flatIndex: 0,
    }))

  const settingItems: ResultItem[] = settings.value
    .filter(p => p.label.toLowerCase().includes(q) || p.to.toLowerCase().includes(q))
    .map(p => ({
      key: `setting:${p.to}`,
      label: p.label,
      meta: p.to,
      to: p.to,
      kind: 'setting' as const,
      flatIndex: 0,
    }))

  return [build('Programs', programItems), build('Pages', pageItems), build('Settings', settingItems)].filter(
    (g): g is ResultGroup => g !== null,
  )
})

const flat = computed(() => groups.value.flatMap(g => g.items))
const totalCount = computed(() => groups.value.reduce((sum, g) => sum + g.total, 0))

function isRunning(status?: ProcessStatus) {
  return !!status && RUNNING_STATUSES.includes(status)
}

function close() {
  open.value = false
  activeIndex.value = 0
}

function onFocus() {
  if (query.value.trim()) {
    open.value = true
    activeIndex.value = 0
  }
}

function onInput() {
  if (!query.value.trim()) {
    close()
    return
  }
  open.value = true
  activeIndex.value = 0
}

function clear() {
  query.value = ''
  close()
  inputEl.value?.focus()
}

function select(item: ResultItem | undefined) {
  if (!item) return
  void router.push(item.to)
  query.value = ''
  close()
  inputEl.value?.blur()
}

function onKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    close()
    inputEl.value?.blur()
    return
  }
  if (!open.value || !flat.value.length) return
  if (e.key === 'ArrowDown') {
    e.preventDefault()
    activeIndex.value = (activeIndex.value + 1) % flat.value.length
  } else if (e.key === 'ArrowUp') {
    e.preventDefault()
    activeIndex.value = (activeIndex.value - 1 + flat.value.length) % flat.value.length
  } else if (e.key === 'Enter') {
    e.preventDefault()
    select(flat.value[activeIndex.value])
  }
}

function isTypingTarget(target: EventTarget | null) {
  const el = target as HTMLElement | null
  if (!el) return false
  const tag = el.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || el.isContentEditable
}

function onWindowKeydown(e: KeyboardEvent) {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
    e.preventDefault()
    inputEl.value?.focus()
    return
  }
  if (e.key === '/' && !isTypingTarget(e.target) && !open.value) {
    e.preventDefault()
    inputEl.value?.focus()
  }
}

function onDocumentClick(e: MouseEvent) {
  if (!rootEl.value?.contains(e.target as Node)) close()
}

watch(query, () => {
  if (!query.value.trim()) close()
})

onMounted(() => {
  document.addEventListener('keydown', onWindowKeydown)
  document.addEventListener('click', onDocumentClick)
  if (!store.programs.length && !store.isLoading) {
    void store.fetchPrograms().catch(() => {})
  }
})

onUnmounted(() => {
  document.removeEventListener('keydown', onWindowKeydown)
  document.removeEventListener('click', onDocumentClick)
})
</script>

<template>
  <div ref="rootEl" class="relative min-w-0 w-full max-w-[360px]">
    <div
      class="flex h-[34px] items-center gap-2 rounded-[10px] border border-transparent bg-muted/60 px-2.5 transition-colors focus-within:border-primary/45 focus-within:bg-card focus-within:ring-[3px] focus-within:ring-primary/10"
    >
      <Search class="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
      <input
        ref="inputEl"
        v-model="query"
        type="text"
        class="min-w-0 flex-1 bg-transparent text-xs outline-none placeholder:text-muted-foreground/85"
        placeholder="Search programs, pages, settings…"
        autocomplete="off"
        spellcheck="false"
        aria-label="Global search"
        @focus="onFocus"
        @input="onInput"
        @keydown="onKeydown"
      />
      <button
        v-if="query"
        type="button"
        class="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-md text-muted-foreground/70 transition-colors hover:bg-muted hover:text-foreground"
        title="Clear"
        @click="clear"
      >
        <X class="h-3 w-3" />
      </button>
      <span
        v-else
        class="hidden shrink-0 items-center rounded-[5px] border border-border bg-card px-1.5 font-mono text-[10px] leading-[19px] text-muted-foreground sm:inline-flex"
      >⌘K</span>
    </div>

    <div
      v-if="open"
      class="absolute left-0 top-[calc(100%+6px)] z-50 w-[400px] max-w-[86vw] rounded-[13px] border border-border bg-card p-1.5 shadow-[0_12px_32px_hsl(220_25%_10%/0.14),0_2px_6px_hsl(220_25%_10%/0.06)]"
    >
      <template v-if="flat.length">
        <div
          v-for="group in groups"
          :key="group.label"
          class="py-1 [&+&]:border-t [&+&]:border-border/50"
        >
          <div class="flex items-center justify-between px-2.5 pb-1 pt-1.5">
            <span class="text-[10px] font-semibold uppercase tracking-[0.07em] text-muted-foreground">
              {{ group.label }}
            </span>
            <span class="text-[10px] tabular-nums text-muted-foreground">{{ group.total }}</span>
          </div>
          <button
            v-for="item in group.items"
            :key="item.key"
            type="button"
            class="flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left text-xs transition-colors"
            :class="activeIndex === item.flatIndex ? 'bg-muted/75 text-foreground' : 'text-foreground hover:bg-muted/75'"
            @mouseenter="activeIndex = item.flatIndex"
            @click="select(item)"
          >
            <span
              v-if="item.kind === 'program'"
              class="h-[7px] w-[7px] shrink-0 rounded-full"
              :class="isRunning(item.status) ? 'bg-success' : 'bg-muted-foreground/45'"
            ></span>
            <Settings2 v-else-if="item.kind === 'setting'" class="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <FileText v-else class="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span class="min-w-0 flex-1 truncate">{{ item.label }}</span>
            <span class="shrink-0 text-[11px] text-muted-foreground">{{ item.meta }}</span>
          </button>
          <div v-if="group.hidden > 0" class="px-2.5 pb-1 pt-0.5 text-[11px] text-muted-foreground">
            +{{ group.hidden }} more — keep typing to narrow
          </div>
        </div>
        <div class="mt-0.5 flex items-center gap-3 border-t border-border/50 px-2.5 pb-0.5 pt-1.5 text-[10.5px] text-muted-foreground">
          <span class="inline-flex items-center gap-1">
            <span class="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[5px] border border-border bg-card px-1 font-mono text-[10px]">↑</span>
            <span class="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[5px] border border-border bg-card px-1 font-mono text-[10px]">↓</span>
            navigate
          </span>
          <span class="inline-flex items-center gap-1">
            <span class="inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-[5px] border border-border bg-card px-1 font-mono text-[10px]">↵</span>
            open
          </span>
          <span class="ml-auto tabular-nums">{{ totalCount }} result{{ totalCount === 1 ? '' : 's' }}</span>
        </div>
      </template>
      <div v-else class="px-2.5 py-3.5 text-center text-xs text-muted-foreground">
        No matching programs, pages or settings
      </div>
    </div>
  </div>
</template>
