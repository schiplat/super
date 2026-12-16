/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly DEV: boolean;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

interface Window {
  /** Injected by superd: edition/config manifest for the shell. */
  __SUPER_CONFIG__?: {
    edition?: string;
    auth_required?: boolean;
    version?: string;
  };
}
