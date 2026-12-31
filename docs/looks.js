{
  const shot = document.getElementById('shot');
  const buttons = document.querySelectorAll('.looks button');
  const base = shot.dataset.base;
  for (const b of buttons) b.addEventListener('click', () => {
    const look = b.dataset.look;
    document.documentElement.dataset.look = look;
    shot.srcset = `${base}${look}-small.webp 878w, ${base}${look}.webp 1756w`;
    shot.src = `${base}${look}.webp`;
    shot.alt = b.dataset.alt;
    for (const o of buttons) o.setAttribute('aria-pressed', o === b);
  });
}
