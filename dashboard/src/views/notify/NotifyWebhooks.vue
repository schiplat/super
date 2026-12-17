<script setup lang="ts">
import apiClient from '@/api/client';
import { useAuthStore } from '@/stores/auth';
import BasePagination from '@/components/BasePagination.vue'
import UiSwitch from '@/components/ui/UiSwitch.vue';
import UiButton from '@/components/ui/UiButton.vue';
import UiDialog from '@/components/ui/UiDialog.vue';
import { alertDialog, confirmDialog } from '@/lib/app-dialog';
import { ref, onMounted, onUnmounted, computed, inject, watch, type Ref } from 'vue';
import {
  Bell, Search, Send, Pencil, Trash2, ExternalLink,
  Link as LinkIcon, Lock, Plus, Zap, Timer, Layers, ChevronDown,
} from 'lucide-vue-next';
import {
  type NotificationConfig, type ChannelConfig, type NotifyStats,
  TRIGGER_OPTIONS, NOTIFICATION_TYPES,
} from '@/types/notification';
import { v4 as uuidv4 } from 'uuid';
import type { NotifyCounts, NotifyHeaderAction } from './NotifyLayout.vue';

const authStore = useAuthStore();
const canEdit = computed(() => authStore.canOperate);
const headerAction = inject<Ref<NotifyHeaderAction>>('notifyHeaderAction');
const counts = inject<NotifyCounts | null>('notifyCounts', null);

const EVENT_OPTIONS = TRIGGER_OPTIONS.filter(t => t.value !== '*');

const templateHint = '{{ json_quote rendered_markdown }}';
const payloadHint = '{{ json_quote payload }}';
const TEMPLATE_DOCS_URL =
  'https://super.docs.sconts.com/docs/05-advanced-management/event-notifications/#template-variables';

/**
 * Generic starter body for custom webhook receivers: valid JSON that forwards
 * the event type, pre-rendered text and the raw payload. Mirrors the example
 * in the public docs (event-notifications → Custom templates).
 */
const DEFAULT_WEBHOOK_TEMPLATE = `{
  "event": "{{ type }}",
  "summary": {{ json_quote rendered_summary }},
  "message": {{ json_quote rendered_markdown }},
  "host": "{{ system_hostname }}",
  "version": "{{ system_version }}",
  "data": {{ json_quote payload }}
}`;

const DEFAULT_COOLDOWN_SECS = 60;
const DEFAULT_WINDOW_SECS = 30;
const DEFAULT_MAX_EVENTS = 10;

const PLATFORM_DOTS: Record<string, string> = {
  slack: '#611f69',
  dingtalk: '#1677ff',
  feishu: '#3370ff',
  wecom: '#07c160',
  teams: '#6264a7',
};

function getTypeInfo(type: string) {
  const normalized = type === 'lark' || type === 'feishu' ? 'feishu'
    : type === 'wechat' || type === 'wechat_work' ? 'wecom'
    : type === 'msteams' ? 'teams'
    : type;
  return NOTIFICATION_TYPES.find(t => t.value === normalized) || NOTIFICATION_TYPES[0];
}

function platformDot(type: string): string {
  return PLATFORM_DOTS[getTypeInfo(type).value] || 'hsl(var(--primary))';
}

function eventLabel(value: string): string {
  return TRIGGER_OPTIONS.find(o => o.value === value)?.label ?? value;
}

function shortEventLabel(value: string): string {
  return eventLabel(value)
    .replace(/^Process /, '')
    .replace(/^System /, '')
    .replace(' / Crash', '')
    .replace(' (Backoff)', '');
}

function ensureStrategyDefaults(ch: ChannelConfig) {
  if (!ch.strategy?.mode) {
    ch.strategy = ch.cooldown_secs > 0
      ? { mode: 'cooldown', cooldown_secs: ch.cooldown_secs }
      : { mode: 'immediate' };
  }
  const strategy = ch.strategy;
  if (strategy.mode === 'cooldown') {
    const n = strategy.cooldown_secs ?? ch.cooldown_secs;
    strategy.cooldown_secs = n && n > 0 ? n : DEFAULT_COOLDOWN_SECS;
  }
  if (strategy.mode === 'batch') {
    strategy.window_secs = strategy.window_secs && strategy.window_secs > 0
      ? strategy.window_secs
      : DEFAULT_WINDOW_SECS;
    strategy.max_events = strategy.max_events && strategy.max_events > 0
      ? strategy.max_events
      : DEFAULT_MAX_EVENTS;
  }
}

type ChannelForm = ChannelConfig & { strategy: NonNullable<ChannelConfig['strategy']> };

function normalizeChannel(ch: ChannelConfig): ChannelForm {
  const out: ChannelConfig = JSON.parse(JSON.stringify(ch));
  out.type = getTypeInfo(out.type).value as ChannelConfig['type'];
  out.triggers = Array.isArray(out.triggers) ? out.triggers : [];
  out.config = out.config || { url: '', headers: {} };
  out.config.headers = out.config.headers || {};
  out.template = out.template ?? null;
  ensureStrategyDefaults(out);
  return out as ChannelForm;
}

function blankChannel(): ChannelForm {
  return {
    id: uuidv4(),
    name: '',
    type: 'webhook',
    triggers: ['*'],
    include_log_tail: true,
    cooldown_secs: 0,
    strategy: { mode: 'immediate' },
    config: { url: '', headers: {} },
    template: null,
  };
}

// ---------------------------------------------------------------- state

const loading = ref(false);
const saving = ref(false);
const testingId = ref<string | null>(null);
const modalOpen = ref(false);
const modalMode = ref<'create' | 'edit'>('create');
const advancedOpen = ref(false);
const form = ref<ChannelForm>(blankChannel());
const formHeaders = ref<{ key: string; value: string }[]>([{ key: '', value: '' }]);
const search = ref('');
const platformFilter = ref('');

const config = ref<NotificationConfig>({ channels: [], inhibition_rules: [] });
const stats = ref<NotifyStats>({ success: 0, failed: 0, suppressed: 0, snapshots: [], channels: {} });

const typeInfo = computed(() => getTypeInfo(form.value.type));
const strategyMode = computed(() => form.value.strategy?.mode || 'immediate');
const templateDraft = computed({
  get: () => form.value.template ?? '',
  set: (value: string) => {
    form.value.template = value.trim() ? value : null;
  },
});

function insertDefaultTemplate() {
  templateDraft.value = DEFAULT_WEBHOOK_TEMPLATE;
}

function syncCounts() {
  if (!counts) return;
  counts.webhooks = config.value.channels.length;
  counts.rules = config.value.inhibition_rules?.length ?? 0;
}

function channelStat(chId: string): { success: number; failed: number; suppressed: number; aggregated: number } {
  return stats.value.channels?.[chId] ?? { success: 0, failed: 0, suppressed: 0, aggregated: 0 };
}

const filteredChannels = computed(() => {
  const q = search.value.trim().toLowerCase();
  return config.value.channels.filter(ch => {
    if (platformFilter.value && getTypeInfo(ch.type).value !== platformFilter.value) return false;
    if (!q) return true;
    const haystack = [ch.name, ch.config?.url || '', getTypeInfo(ch.type).label, ...ch.triggers.map(eventLabel)]
      .join(' ')
      .toLowerCase();
    return haystack.includes(q);
  });
});

const channelPage = ref(1);
const channelPageSize = ref(10);
const pagedChannels = computed(() => {
  const start = (channelPage.value - 1) * channelPageSize.value;
  return filteredChannels.value.slice(start, start + channelPageSize.value);
});

watch([search, platformFilter, channelPageSize], () => {
  channelPage.value = 1;
});
watch(() => filteredChannels.value.length, (len) => {
  const max = Math.max(1, Math.ceil(len / channelPageSize.value));
  if (channelPage.value > max) channelPage.value = max;
});

function triggerSummary(ch: ChannelConfig): { labels: string[]; extra: number } {
  if (ch.triggers.includes('*')) return { labels: [], extra: 0 };
  const labels = ch.triggers.slice(0, 2).map(shortEventLabel);
  return { labels, extra: Math.max(0, ch.triggers.length - 2) };
}

function strategySummary(ch: ChannelConfig): { label: string; sub: string } {
  const mode = ch.strategy?.mode || (ch.cooldown_secs > 0 ? 'cooldown' : 'immediate');
  if (mode === 'cooldown') {
    return { label: 'Cooldown', sub: `${ch.strategy?.cooldown_secs ?? ch.cooldown_secs ?? DEFAULT_COOLDOWN_SECS}s between sends` };
  }
  if (mode === 'batch') {
    return {
      label: 'Batch',
      sub: `${ch.strategy?.window_secs ?? DEFAULT_WINDOW_SECS}s window · max ${ch.strategy?.max_events ?? DEFAULT_MAX_EVENTS}`,
    };
  }
  return { label: 'Immediate', sub: 'Every event' };
}

async function fetchStats() {
  try {
    const res = await apiClient.get<NotifyStats>('/api/v1/system/notify/stats');
    stats.value = res.data;
  } catch {
    // stats are best-effort
  }
}

async function fetchConfig(showSpinner: boolean) {
  if (showSpinner) loading.value = true;
  try {
    const [cfgRes, statsRes] = await Promise.all([
      apiClient.get<NotificationConfig>('/api/v1/system/notify'),
      apiClient.get<NotifyStats>('/api/v1/system/notify/stats').catch(() => null),
    ]);
    config.value = {
      ...cfgRes.data,
      channels: (cfgRes.data.channels || []).map(normalizeChannel),
      inhibition_rules: cfgRes.data.inhibition_rules || [],
    };
    if (statsRes?.data) stats.value = statsRes.data;
    syncCounts();
  } catch (e) {
    console.error(e);
    await alertDialog('Failed to load notification config', {
      title: 'Load failed',
      variant: 'destructive',
    });
  } finally {
    if (showSpinner) loading.value = false;
  }
}

// Keep the header action in sync with the resolved role: on a hard refresh the
// profile loads after this page mounts, so setting it once in onMounted misses
// Admin/Operator and the Create button never appears.
let ownedHeaderAction: NotifyHeaderAction = null;
watch(
  canEdit,
  (editable) => {
    if (!headerAction) return;
    ownedHeaderAction = editable ? { label: 'New Webhook', onClick: openCreate } : null;
    headerAction.value = ownedHeaderAction;
  },
  { immediate: true },
);

onMounted(async () => {
  await fetchConfig(true);
});

onUnmounted(() => {
  // Only clear our own action: when switching tabs the next page may install
  // its action before this component's unmount runs.
  if (headerAction && headerAction.value === ownedHeaderAction) {
    headerAction.value = null;
  }
});

// ---------------------------------------------------------------- modal

function initFormHeaders(ch: ChannelConfig) {
  const entries = Object.entries(ch.config.headers || {}).map(([k, v]) => ({ key: k, value: v }));
  formHeaders.value = entries.length ? entries : [{ key: '', value: '' }];
}

function openCreate() {
  if (!authStore.canOperate) return;
  form.value = blankChannel();
  initFormHeaders(form.value);
  advancedOpen.value = false;
  modalMode.value = 'create';
  modalOpen.value = true;
}

function openEdit(ch: ChannelConfig) {
  if (!authStore.canOperate) return;
  form.value = normalizeChannel(ch);
  initFormHeaders(form.value);
  advancedOpen.value = false;
  modalMode.value = 'edit';
  modalOpen.value = true;
}

function syncHeadersToForm() {
  const headers: Record<string, string> = {};
  formHeaders.value.forEach(item => {
    const key = item.key.trim();
    if (key) headers[key] = item.value.trim();
  });
  form.value.config.headers = headers;
}

function addHeaderRow() {
  formHeaders.value.push({ key: '', value: '' });
}

function removeHeaderRow(idx: number) {
  formHeaders.value.splice(idx, 1);
}

function setAllEvents(checked: boolean) {
  form.value.triggers = checked ? ['*'] : [];
}

function toggleTrigger(value: string, checked: boolean) {
  const set = new Set(form.value.triggers.filter(v => v !== '*'));
  if (checked) set.add(value);
  else set.delete(value);
  form.value.triggers = Array.from(set);
}

function setStrategyMode(mode: 'immediate' | 'cooldown' | 'batch') {
  if (!form.value.strategy) form.value.strategy = { mode: 'immediate' };
  form.value.strategy.mode = mode;
  ensureStrategyDefaults(form.value);
}

function validateForm(requireName: boolean): string | null {
  if (requireName && !form.value.name.trim()) return 'Name is required.';
  const url = (form.value.config.url || '').trim();
  if (!url) return 'Webhook URL is required.';
  const lower = url.toLowerCase();
  if (!lower.startsWith('http://') && !lower.startsWith('https://')) {
    return 'URL must start with http:// or https://';
  }
  return null;
}

async function saveForm() {
  if (!authStore.canOperate) return;
  const error = validateForm(true);
  if (error) {
    await alertDialog(error, { title: 'Validation' });
    return;
  }
  syncHeadersToForm();
  form.value.name = form.value.name.trim();
  form.value.config.url = form.value.config.url.trim();
  saving.value = true;
  try {
    if (modalMode.value === 'create') {
      // A new channel carries a fresh UUID that is not yet in the stored
      // config; PUT /notify/channel only updates an existing id and would
      // return 400 "channel not found". Persist the whole config instead,
      // mirroring the delete path so rules and delivery settings are kept.
      await apiClient.put('/api/v1/system/notify', {
        channels: [...config.value.channels, form.value],
        inhibition_rules: config.value.inhibition_rules || [],
        ...(config.value.delivery_keep_days != null ? { delivery_keep_days: config.value.delivery_keep_days } : {}),
        ...(config.value.delivery_db != null ? { delivery_db: config.value.delivery_db } : {}),
      });
    } else {
      await apiClient.put('/api/v1/system/notify/channel', form.value);
    }
    modalOpen.value = false;
    await fetchConfig(false);
    await alertDialog(`Channel "${form.value.name}" saved!`, { title: 'Saved' });
  } catch (e: any) {
    await alertDialog(`Save failed: ${e.response?.data || e.message}`, {
      title: 'Save failed',
      variant: 'destructive',
    });
  } finally {
    saving.value = false;
  }
}

async function testForm() {
  if (!authStore.canOperate) return;
  const error = validateForm(false);
  if (error) {
    await alertDialog(error, { title: 'Validation' });
    return;
  }
  syncHeadersToForm();
  testingId.value = '__form__';
  try {
    await apiClient.post('/api/v1/system/notify/test', form.value);
    await alertDialog(`Test sent to "${form.value.name || 'this channel'}"! Check your webhook receiver.`, {
      title: 'Test sent',
    });
    await fetchStats();
  } catch (e: any) {
    await alertDialog(`Test failed: ${e.response?.data || e.message}`, {
      title: 'Test failed',
      variant: 'destructive',
    });
  } finally {
    testingId.value = null;
  }
}

async function testChannel(ch: ChannelConfig) {
  if (!authStore.canOperate) return;
  if (!ch.config.url || !ch.config.url.trim()) {
    await alertDialog('Please enter a Webhook URL before testing.', { title: 'Missing URL' });
    return;
  }
  testingId.value = ch.id;
  try {
    await apiClient.post('/api/v1/system/notify/test', ch);
    await alertDialog(`Test sent to "${ch.name}"! Check your webhook receiver.`, { title: 'Test sent' });
    await fetchStats();
  } catch (e: any) {
    await alertDialog(`Test failed: ${e.response?.data || e.message}`, {
      title: 'Test failed',
      variant: 'destructive',
    });
  } finally {
    testingId.value = null;
  }
}

async function removeChannel(ch: ChannelConfig) {
  if (!authStore.canOperate) return;
  const ok = await confirmDialog(`Delete "${ch.name || 'this channel'}"? This cannot be undone.`, {
    title: 'Delete channel',
    confirmLabel: 'Delete',
    variant: 'destructive',
  });
  if (!ok) return;
  try {
    await apiClient.put('/api/v1/system/notify', {
      channels: config.value.channels.filter(c => c.id !== ch.id),
      inhibition_rules: config.value.inhibition_rules || [],
      ...(config.value.delivery_keep_days != null ? { delivery_keep_days: config.value.delivery_keep_days } : {}),
      ...(config.value.delivery_db != null ? { delivery_db: config.value.delivery_db } : {}),
    });
    await fetchConfig(false);
  } catch (e: any) {
    await alertDialog(`Delete failed: ${e.response?.data || e.message}`, {
      title: 'Delete failed',
      variant: 'destructive',
    });
  }
}
</script>

<template>
  <div class="space-y-4">
    <p v-if="!canEdit" class="text-xs text-muted-foreground">View only — secrets redacted. Admin or Operator required to edit.</p>

    <div v-if="loading" class="flex justify-center py-16">
      <span class="inline-block w-6 h-6 border-2 border-muted-foreground/20 border-t-foreground/50 rounded-full animate-spin"></span>
    </div>

    <div
      v-else
      class="overflow-hidden rounded-2xl bg-card ring-1 ring-border/60 shadow-[0_1px_2px_hsl(220_20%_20%/0.04),0_2px_8px_hsl(220_20%_20%/0.03)]"
    >
      <!-- Toolbar -->
      <div class="flex flex-wrap items-center justify-between gap-3 border-b border-border/40 px-5 py-3">
        <div class="flex min-w-0 flex-1 flex-wrap items-center gap-2">
          <div class="relative min-w-[200px] max-w-[300px] flex-1">
            <Search class="w-3.5 h-3.5 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground/60 pointer-events-none" />
            <input
              v-model="search"
              type="search"
              placeholder="Search webhooks..."
              aria-label="Search webhooks"
              class="field-control field-control-sm !pl-8 !text-xs"
            />
          </div>
          <select v-model="platformFilter" aria-label="Filter by platform" class="field-control field-control-sm !w-auto !text-xs">
            <option value="">All platforms</option>
            <option v-for="pt in NOTIFICATION_TYPES" :key="pt.value" :value="pt.value">{{ pt.label }}</option>
          </select>
        </div>
        <span class="text-xs text-muted-foreground tabular-nums">
          {{ filteredChannels.length }} of {{ config.channels.length }} channel(s)
        </span>
      </div>

      <!-- Table -->
      <div class="data-table-scroll">
        <table class="data-table min-w-[820px]">
          <thead>
            <tr>
              <th>Channel</th>
              <th>Endpoint</th>
              <th>Events</th>
              <th>Strategy</th>
              <th>Delivery</th>
              <th class="text-right">Actions</th>
            </tr>
          </thead>
          <tbody>
            <template v-if="filteredChannels.length === 0">
              <tr class="!border-0">
                <td colspan="6">
                  <div class="flex flex-col items-center px-5 py-12 text-center">
                    <div class="mb-3 flex h-11 w-11 items-center justify-center rounded-2xl bg-muted text-muted-foreground/60">
                      <Bell class="w-5 h-5" />
                    </div>
                    <template v-if="config.channels.length === 0">
                      <p class="text-sm font-medium text-foreground/80">No webhooks yet</p>
                      <p class="mt-1 max-w-xs text-xs text-muted-foreground">
                        Connect Slack, DingTalk, Feishu, WeCom, Teams, or a custom webhook.
                      </p>
                      <UiButton v-if="canEdit" size="sm" class="mt-4 gap-1.5" @click="openCreate">
                        <Plus class="w-3.5 h-3.5" /> Create Webhook
                      </UiButton>
                    </template>
                    <template v-else>
                      <p class="text-sm font-medium text-foreground/80">No matching webhooks</p>
                      <p class="mt-1 text-xs text-muted-foreground">Try a different search term or platform filter.</p>
                    </template>
                  </div>
                </td>
              </tr>
            </template>

            <template v-else>
            <tr v-for="ch in pagedChannels" :key="ch.id" class="hover:bg-muted/25">
              <td>
                <div class="cell-main">{{ ch.name || 'Untitled' }}</div>
                <div class="cell-meta mt-0.5 flex items-center gap-1.5">
                  <span class="inline-block h-1.5 w-1.5 rounded-full" :style="{ backgroundColor: platformDot(ch.type) }"></span>
                  {{ getTypeInfo(ch.type).label }}
                </div>
              </td>
              <td>
                <span v-if="ch.config.url" class="inline-flex max-w-[250px] items-center gap-1.5 text-xs text-muted-foreground">
                  <span class="truncate font-mono">{{ ch.config.url }}</span>
                  <Lock v-if="ch.config.secret" class="w-3 h-3 shrink-0 text-muted-foreground/50" />
                </span>
                <span v-else class="text-xs text-muted-foreground/40">No URL</span>
              </td>
              <td>
                <div class="flex flex-wrap items-center gap-1">
                  <span
                    v-if="ch.triggers.includes('*')"
                    class="inline-flex items-center rounded-md bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary"
                  >All events</span>
                  <template v-else-if="ch.triggers.length">
                    <span
                      v-for="label in triggerSummary(ch).labels"
                      :key="label"
                      class="inline-flex items-center rounded-md bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary"
                    >{{ label }}</span>
                    <span
                      v-if="triggerSummary(ch).extra"
                      class="inline-flex items-center rounded-md bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground"
                    >+{{ triggerSummary(ch).extra }}</span>
                  </template>
                  <span v-else class="text-xs text-muted-foreground/40">None</span>
                </div>
              </td>
              <td>
                <div class="cell-main !font-medium">{{ strategySummary(ch).label }}</div>
                <div class="cell-meta mt-0.5 tabular-nums">{{ strategySummary(ch).sub }}</div>
              </td>
              <td>
                <div class="flex items-center gap-1.5 text-xs tabular-nums">
                  <span class="font-semibold text-success">{{ channelStat(ch.id).success }}</span>
                  <span class="text-border">/</span>
                  <span class="font-semibold" :class="channelStat(ch.id).failed ? 'text-destructive' : 'text-muted-foreground'">
                    {{ channelStat(ch.id).failed }}
                  </span>
                  <span class="text-[11px] text-muted-foreground">ok / fail</span>
                </div>
              </td>
              <td class="text-right">
                <div v-if="canEdit" class="inline-flex items-center gap-0.5">
                  <button
                    type="button"
                    class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                    :disabled="!!testingId"
                    title="Send test"
                    @click="testChannel(ch)"
                  >
                    <span v-if="testingId === ch.id" class="inline-block w-3 h-3 border-2 border-muted-foreground/30 border-t-foreground/60 rounded-full animate-spin"></span>
                    <Send v-else class="w-3.5 h-3.5" />
                  </button>
                  <button
                    type="button"
                    class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                    title="Edit"
                    @click="openEdit(ch)"
                  >
                    <Pencil class="w-3.5 h-3.5" />
                  </button>
                  <button
                    type="button"
                    class="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-destructive/10 hover:text-destructive"
                    title="Delete"
                    @click="removeChannel(ch)"
                  >
                    <Trash2 class="w-3.5 h-3.5" />
                  </button>
                </div>
                <span v-else class="text-muted-foreground/30">—</span>
              </td>
            </tr>
            </template>
          </tbody>
        </table>
      </div>
      <BasePagination
        v-model:page="channelPage"
        v-model:page-size="channelPageSize"
        :total="filteredChannels.length"
        noun="channels"
      />
    </div>

    <!-- Create / Edit modal -->
    <UiDialog
      v-model:open="modalOpen"
      size="xl"
      :title="modalMode === 'edit' ? 'Edit Webhook' : 'New Webhook'"
      :description="modalMode === 'edit'
        ? 'Update channel settings. Changes take effect immediately after saving.'
        : 'Send process and system events to Slack, DingTalk, Feishu, WeCom, Teams, or a custom endpoint.'"
    >
      <div class="space-y-5">
        <!-- Basics -->
        <section>
          <h4 class="mb-2.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">Basics</h4>
          <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <div class="space-y-1.5">
              <label for="wh-name" class="flex items-center gap-1 text-xs text-muted-foreground">
                Name <span class="text-destructive">*</span>
              </label>
              <input id="wh-name" v-model="form.name" type="text" placeholder="Production Alerts" class="field-control !h-9 !text-[13px]" />
            </div>
            <div class="space-y-1.5">
              <label for="wh-platform" class="text-xs text-muted-foreground">Platform</label>
              <select id="wh-platform" v-model="form.type" class="field-control !h-9 !text-[13px]">
                <option v-for="pt in NOTIFICATION_TYPES" :key="pt.value" :value="pt.value">{{ pt.label }}</option>
              </select>
            </div>
          </div>
        </section>

        <!-- Endpoint -->
        <section>
          <h4 class="mb-2.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">Endpoint</h4>
          <div class="space-y-1.5">
            <label for="wh-url" class="flex items-center gap-1 text-xs text-muted-foreground">
              Webhook URL <span class="text-destructive">*</span>
            </label>
            <div class="relative">
              <LinkIcon class="w-3.5 h-3.5 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground/50 pointer-events-none" />
              <input
                id="wh-url"
                v-model="form.config.url"
                type="url"
                :placeholder="typeInfo.urlHint"
                class="field-control !h-9 !pl-9 !text-xs font-mono"
              />
            </div>
            <p class="text-[11px] text-muted-foreground/75">HTTPS endpoint that receives the JSON event payload.</p>
          </div>
          <div v-if="typeInfo.showSecret" class="mt-3 space-y-1.5">
            <label for="wh-secret" class="flex items-center gap-1.5 text-xs text-muted-foreground">
              Signing Secret
              <span class="text-[11px] text-muted-foreground/60 font-mono">{{ typeInfo.secretLabel }}</span>
            </label>
            <div class="relative">
              <Lock class="w-3.5 h-3.5 absolute left-3 top-1/2 -translate-y-1/2 text-muted-foreground/50 pointer-events-none" />
              <input
                id="wh-secret"
                v-model="form.config.secret"
                type="password"
                placeholder="Optional — used to sign requests"
                class="field-control !h-9 !pl-9 !text-xs font-mono"
              />
            </div>
          </div>
        </section>

        <!-- Custom headers -->
        <section>
          <h4 class="mb-2.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">Custom headers</h4>
          <div class="space-y-2">
            <div v-for="(header, hIdx) in formHeaders" :key="hIdx" class="grid grid-cols-[1fr_1fr_34px] gap-2">
              <input v-model="header.key" type="text" placeholder="Header" class="field-control field-control-sm !text-xs font-mono" />
              <input v-model="header.value" type="text" placeholder="Value" class="field-control field-control-sm !text-xs font-mono" />
              <button
                type="button"
                class="inline-flex h-8 w-8 items-center justify-center rounded-lg text-muted-foreground/50 transition-colors hover:bg-destructive/10 hover:text-destructive"
                title="Remove header"
                @click="removeHeaderRow(hIdx)"
              >
                <Trash2 class="w-3.5 h-3.5" />
              </button>
            </div>
            <button
              type="button"
              class="flex h-8 w-full items-center justify-center gap-1 rounded-lg border border-dashed border-border text-xs text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
              @click="addHeaderRow"
            >
              <Plus class="w-3 h-3" /> Add header
            </button>
          </div>
        </section>

        <!-- Events -->
        <section>
          <h4 class="mb-2.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">Events</h4>
          <div class="flex flex-wrap gap-1.5">
            <label
              class="inline-flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition-colors"
              :class="form.triggers.includes('*') ? 'border-primary/45 bg-primary/5 text-foreground' : 'border-border hover:bg-muted/40'"
            >
              <input
                type="checkbox"
                class="w-3.5 h-3.5 rounded accent-primary"
                :checked="form.triggers.includes('*')"
                @change="(e: Event) => setAllEvents((e.target as HTMLInputElement).checked)"
              />
              All events
            </label>
            <label
              v-for="opt in EVENT_OPTIONS"
              :key="opt.value"
              class="inline-flex cursor-pointer items-center gap-2 rounded-lg border px-2.5 py-1.5 text-xs transition-colors"
              :class="[
                form.triggers.includes('*') ? 'pointer-events-none opacity-40' : '',
                !form.triggers.includes('*') && form.triggers.includes(opt.value)
                  ? 'border-primary/45 bg-primary/5 text-foreground'
                  : 'border-border hover:bg-muted/40',
              ]"
            >
              <input
                type="checkbox"
                class="w-3.5 h-3.5 rounded accent-primary"
                :checked="form.triggers.includes(opt.value)"
                :disabled="form.triggers.includes('*')"
                @change="(e: Event) => toggleTrigger(opt.value, (e.target as HTMLInputElement).checked)"
              />
              {{ opt.label }}
            </label>
          </div>
          <label class="mt-3 flex cursor-pointer items-center gap-3">
            <UiSwitch v-model="form.include_log_tail" />
            <span class="text-[13px]">Attach log tail <span class="text-[11px] text-muted-foreground">(last 2KB stderr)</span></span>
          </label>
        </section>

        <!-- Advanced: collapsible custom body template -->
        <section class="rounded-xl border border-border/60">
          <button
            type="button"
            class="flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left"
            :aria-expanded="advancedOpen"
            aria-controls="wh-advanced-panel"
            @click="advancedOpen = !advancedOpen"
          >
            <span class="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">
              Advanced
              <span v-if="form.template" class="rounded-full bg-primary/10 px-1.5 py-0.5 text-[10px] font-medium normal-case tracking-normal text-primary">
                Custom template
              </span>
            </span>
            <ChevronDown
              class="w-3.5 h-3.5 shrink-0 text-muted-foreground transition-transform"
              :class="{ 'rotate-180': advancedOpen }"
            />
          </button>
          <div v-if="advancedOpen" id="wh-advanced-panel" class="space-y-1.5 border-t border-border/40 px-3 py-3">
            <div class="flex items-center justify-between gap-2">
              <label for="wh-template" class="flex items-center gap-1.5 text-xs text-muted-foreground">
                Custom template
                <span class="text-[11px] text-muted-foreground/60">Handlebars · optional</span>
              </label>
              <a
                :href="TEMPLATE_DOCS_URL"
                target="_blank"
                rel="noopener noreferrer"
                class="inline-flex items-center gap-1 text-[11px] font-medium text-primary hover:underline"
              >
                Template variables
                <ExternalLink class="w-3 h-3" />
              </a>
            </div>
            <textarea
              id="wh-template"
              v-model="templateDraft"
              rows="8"
              spellcheck="false"
              :placeholder="DEFAULT_WEBHOOK_TEMPLATE"
              class="field-control min-h-[160px] w-full resize-y !text-xs font-mono leading-relaxed"
            />
            <div class="flex flex-wrap items-start justify-between gap-2">
              <p class="text-[11px] leading-relaxed text-muted-foreground/75">
                Overrides the request body for this channel; leave empty to use the platform preset or
                default envelope. Available variables:
                <code class="font-mono">type</code>,
                <code class="font-mono">payload</code>,
                <code class="font-mono">rendered_markdown</code>,
                <code class="font-mono">rendered_summary</code>,
                <code class="font-mono">system_hostname</code>,
                <code class="font-mono">system_version</code>.
                Use <code class="font-mono">{{ templateHint }}</code> for JSON strings and
                <code class="font-mono">{{ payloadHint }}</code> for the raw event payload.
              </p>
              <button
                type="button"
                class="shrink-0 rounded-lg border border-border px-2 py-1 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
                @click="insertDefaultTemplate"
              >
                Insert default template
              </button>
            </div>
          </div>
        </section>

        <!-- Delivery strategy -->
        <section>
          <h4 class="mb-2.5 flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">
            Delivery strategy
            <a
              href="https://super.docs.sconts.com/docs/05-advanced-management/event-notifications/#storm-suppression"
              target="_blank"
              rel="noopener noreferrer"
              class="text-muted-foreground/50 hover:text-primary"
              title="Docs"
            >
              <ExternalLink class="w-3 h-3" />
            </a>
          </h4>
          <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
            <label
              class="relative flex cursor-pointer flex-col gap-1 rounded-xl border p-2.5 transition-colors"
              :class="strategyMode === 'immediate' ? 'border-primary/55 bg-primary/5 ring-2 ring-primary/10' : 'border-border hover:bg-muted/40'"
            >
              <input type="radio" name="wh-strategy" value="immediate" class="sr-only" :checked="strategyMode === 'immediate'" @change="setStrategyMode('immediate')" />
              <span class="flex items-center gap-1.5 text-xs font-semibold" :class="strategyMode === 'immediate' ? 'text-foreground' : ''">
                <Zap class="w-3.5 h-3.5" :class="strategyMode === 'immediate' ? 'text-primary' : 'text-muted-foreground'" /> Immediate
              </span>
              <span class="text-[11px] leading-snug text-muted-foreground">Send every event as it happens.</span>
            </label>
            <label
              class="relative flex cursor-pointer flex-col gap-1 rounded-xl border p-2.5 transition-colors"
              :class="strategyMode === 'cooldown' ? 'border-primary/55 bg-primary/5 ring-2 ring-primary/10' : 'border-border hover:bg-muted/40'"
            >
              <input type="radio" name="wh-strategy" value="cooldown" class="sr-only" :checked="strategyMode === 'cooldown'" @change="setStrategyMode('cooldown')" />
              <span class="flex items-center gap-1.5 text-xs font-semibold">
                <Timer class="w-3.5 h-3.5" :class="strategyMode === 'cooldown' ? 'text-primary' : 'text-muted-foreground'" /> Cooldown
              </span>
              <span class="text-[11px] leading-snug text-muted-foreground">Skip repeated alerts within a window.</span>
            </label>
            <label
              class="relative flex cursor-pointer flex-col gap-1 rounded-xl border p-2.5 transition-colors"
              :class="strategyMode === 'batch' ? 'border-primary/55 bg-primary/5 ring-2 ring-primary/10' : 'border-border hover:bg-muted/40'"
            >
              <input type="radio" name="wh-strategy" value="batch" class="sr-only" :checked="strategyMode === 'batch'" @change="setStrategyMode('batch')" />
              <span class="flex items-center gap-1.5 text-xs font-semibold">
                <Layers class="w-3.5 h-3.5" :class="strategyMode === 'batch' ? 'text-primary' : 'text-muted-foreground'" /> Batch
              </span>
              <span class="text-[11px] leading-snug text-muted-foreground">Aggregate events into one summary.</span>
            </label>
          </div>
          <div v-if="strategyMode === 'cooldown'" class="mt-2.5 flex items-center gap-2 rounded-xl bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
            <span>Wait</span>
            <input v-model.number="form.strategy.cooldown_secs" type="number" min="5" max="300" step="5" class="field-control field-control-sm !w-[68px] !text-center !text-xs font-mono tabular-nums" />
            <span>seconds between sends <span class="text-muted-foreground/60">(default {{ DEFAULT_COOLDOWN_SECS }})</span></span>
          </div>
          <div v-if="strategyMode === 'batch'" class="mt-2.5 flex flex-wrap items-center gap-2 rounded-xl bg-muted/50 px-3 py-2.5 text-xs text-muted-foreground">
            <span>Window</span>
            <input v-model.number="form.strategy.window_secs" type="number" min="5" max="600" step="5" class="field-control field-control-sm !w-[68px] !text-center !text-xs font-mono tabular-nums" />
            <span>s · Max</span>
            <input v-model.number="form.strategy.max_events" type="number" min="2" max="50" step="1" class="field-control field-control-sm !w-[68px] !text-center !text-xs font-mono tabular-nums" />
            <span>events per summary</span>
          </div>
        </section>
      </div>

      <template #footer>
        <div class="flex items-center justify-end gap-2">
          <UiButton variant="outline" size="sm" class="mr-auto gap-1.5" :disabled="!!testingId" @click="testForm">
            <span v-if="testingId === '__form__'" class="inline-block w-3 h-3 border-2 border-muted-foreground/30 border-t-foreground/60 rounded-full animate-spin"></span>
            <Send v-else class="w-3.5 h-3.5" />
            Test
          </UiButton>
          <UiButton variant="ghost" size="sm" @click="modalOpen = false">Cancel</UiButton>
          <UiButton size="sm" class="gap-1.5" :disabled="saving" @click="saveForm">
            <span v-if="saving" class="inline-block w-3 h-3 border-2 border-primary-foreground/30 border-t-primary-foreground rounded-full animate-spin"></span>
            {{ saving ? 'Saving…' : 'Save Webhook' }}
          </UiButton>
        </div>
      </template>
    </UiDialog>
  </div>
</template>

