export const formatCount = new Intl.NumberFormat().format;

export const formatDay = new Intl.DateTimeFormat(undefined, {
  month: 'short',
  day: 'numeric',
}).format;

export const formatPostText = (quote: string) =>
  quote || 'No post text available.';
