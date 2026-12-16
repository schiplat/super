// src/stores/auth.ts
import { defineStore } from 'pinia';
import { ref, computed } from 'vue';
import router from '@/router';
import apiClient from '@/api/client';
import { useCapabilitiesStore } from '@/stores/capabilities';

export type UserRole = 'Viewer' | 'Operator' | 'Admin';
export type CredentialSource = 'secret' | 'token' | 'sso' | 'local';

export interface UserProfile {
  id: string;
  name: string;
  role: UserRole;
  avatar: string;
  /** How this session authenticated — drives the account menu's source label. */
  credential: CredentialSource;
}

const LOCAL_ADMIN: UserProfile = {
  id: 'local',
  name: 'Local',
  role: 'Admin',
  avatar: 'L',
  credential: 'local',
};

export const useAuthStore = defineStore('auth', () => {
  const user = ref<UserProfile | null>(null);
  /** In-flight profile load so refresh races don't redirect before role is known. */
  let profileLoad: Promise<void> | null = null;

  const isAuthenticated = computed(() => !!user.value);
  const isAdmin = computed(() => user.value?.role === 'Admin');
  // Operator and Admin: start / stop / restart / signal
  const canOperate = computed(() => ['Admin', 'Operator'].includes(user.value?.role || ''));
  // Admin only: program edit/delete, stack apply, system reload
  const canManage = computed(() => user.value?.role === 'Admin');

  function applyLocalAdmin() {
    user.value = { ...LOCAL_ADMIN };
  }

  async function fetchProfile() {
    const caps = useCapabilitiesStore();
    await caps.ensureDiscovered();

    // OSS / no auth gate: full local control, no login wall.
    if (!caps.auth) {
      applyLocalAdmin();
      return;
    }

    const token = localStorage.getItem('super_token');
    if (!token) {
      user.value = null;
      return;
    }

    // Ask the server who this session is. `/auth/me` is gateway-agnostic
    // (static secret → root/Admin, SSO → the session's name and role) and
    // readable by every role, unlike the admin token list.
    try {
      const res = await apiClient.get<{
        token_id: string;
        name: string;
        role: string;
        credential?: CredentialSource;
      }>('/api/v1/auth/me');
      const role = res.data.role;
      const credential = res.data.credential ?? 'secret';
      user.value = {
        id: res.data.token_id,
        name: res.data.name,
        role: (role.charAt(0).toUpperCase() + role.slice(1)) as UserRole,
        avatar: (res.data.name || 'U').charAt(0).toUpperCase(),
        credential,
      };
    } catch {
      await logout();
    }
  }

  /** Resolve once; safe to call from layout + page mounts on hard refresh. */
  async function ensureProfile() {
    if (user.value) return;
    if (!profileLoad) {
      profileLoad = fetchProfile().finally(() => {
        profileLoad = null;
      });
    }
    await profileLoad;
  }

  async function logout() {
    const caps = useCapabilitiesStore();
    const token = localStorage.getItem('super_token');
    if (token && caps.auth) {
      try {
        await apiClient.post('/api/v1/auth/logout');
      } catch {
        // Best-effort: still clear local session.
      }
    }
    localStorage.removeItem('super_token');
    user.value = null;

    // Re-discover without the session: Pro nav/routes must disappear.
    await caps.refresh();
    if (!caps.auth) {
      applyLocalAdmin();
      return;
    }
    router.push('/login');
  }

  return {
    user,
    isAuthenticated,
    isAdmin,
    canOperate,
    canManage,
    fetchProfile,
    ensureProfile,
    logout,
  };
});
