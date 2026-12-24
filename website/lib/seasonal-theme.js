export function seasonalTheme(date) {
  const month = date.getMonth() + 1;
  const day = date.getDate();
  const christmas = (month === 12 && day >= 24) || (month === 1 && day <= 7);
  return christmas ? "christmas" : "default";
}
