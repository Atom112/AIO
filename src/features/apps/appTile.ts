/** Two-letter mark for apps without an icon: keeps tiles and sidebar rows visually even. */
export function tileInitials(name: string): string {
  const cleaned = name.trim();
  if (cleaned.length === 0) return '?';
  return Array.from(cleaned).slice(0, 2).join('').toUpperCase();
}
