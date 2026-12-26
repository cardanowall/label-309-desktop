import { clsx, type ClassValue } from 'clsx';
import { twMerge } from 'tailwind-merge';

// Merge conditional class lists and de-duplicate conflicting Tailwind
// utilities (the later token wins). Every styled component composes its
// classes through this so callers can override per-instance without the
// last-class-wins ambiguity of plain string concatenation.
export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}
