import * as SecureStore from 'expo-secure-store';
import { Platform } from 'react-native';
import { z } from 'zod';

/** Enough to cover every notification the feed can show at once. */
const LIMIT = 100;

const SeenSchema = z.array(z.string());

const key = (userId: string) => `ghostpost.notifications.seen.${userId}`;

/** Ids of notifications this user has already seen on this device. */
export async function readSeen(userId: string): Promise<string[]> {
  const raw =
    Platform.OS === 'web'
      ? globalThis.localStorage?.getItem(key(userId))
      : await SecureStore.getItemAsync(key(userId));

  if (!raw) return [];

  try {
    const parsed = SeenSchema.safeParse(JSON.parse(raw));

    return parsed.success ? parsed.data : [];
  } catch {
    return [];
  }
}

export async function writeSeen(userId: string, ids: string[]): Promise<void> {
  const value = JSON.stringify(ids.slice(-LIMIT));

  if (Platform.OS === 'web')
    globalThis.localStorage?.setItem(key(userId), value);
  else await SecureStore.setItemAsync(key(userId), value);
}
