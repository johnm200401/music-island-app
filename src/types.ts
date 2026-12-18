// Shapes the drawer renders (reduced from the Web API in spotify.rs).

export interface Track {
  id: string;
  uri?: string;
  title: string;
  artist: string;
  durationMs: number;
  explicit?: boolean;
  coverUrl?: string | null;
}

export interface Playlist {
  id: string;
  uri?: string;
  name: string;
  subtitle: string;
  coverUrl?: string | null;
  liked?: boolean;
}

export type Account = "unknown" | "out" | "connecting" | "in";
