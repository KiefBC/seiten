// Keep scrolling native for trackpads, touch and keyboard navigation.
customElements.define("seiten-rail", class extends HTMLElement {
  connectedCallback() {
    this.frame = requestAnimationFrame(() => this.start());
  }

  disconnectedCallback() {
    cancelAnimationFrame(this.frame);
    this.events?.abort();
    this.observer?.disconnect();
    clearInterval(this.timer);
    clearTimeout(this.settle);
  }

  start() {
    const rail = this.querySelector(".rail[data-count]");
    if (!rail) return;
    const format = new Intl.DateTimeFormat(undefined, {
      weekday: "short", hour: "numeric", minute: "2-digit",
    });
    for (const el of rail.querySelectorAll("time[data-at]")) {
      const date = new Date(Number(el.dataset.at) * 1000);
      el.textContent = format.format(date);
      el.title = date.toLocaleString();
    }
    const controls = this.querySelector(".rail-controls");
    if (!controls) return;
    this.events = new AbortController();
    const { signal } = this.events;
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    const pause = controls.querySelector("[data-pause]");
    const name = pause.getAttribute("aria-label").split(" ").slice(1).join(" ");
    let paused = motion.matches;
    function render() {
      pause.setAttribute("aria-label", (paused ? "Play " : "Pause ") + name);
      pause.dataset.paused = String(paused);
    }
    render();
    pause.addEventListener("click", () => { paused = !paused; render(); }, { signal });
    motion.addEventListener("change", () => { paused = motion.matches; render(); }, { signal });

    // A non-tabbable copy of the first viewport makes the last-to-first step seamless.
    const count = Number(rail.dataset.count);
    const step = () => rail.children[1].getBoundingClientRect().left -
      rail.children[0].getBoundingClientRect().left;
    const loop = () => count * step();
    this.observer = new ResizeObserver(() => {
      const fits = rail.children[count - 1].offsetLeft - rail.children[0].offsetLeft +
        rail.children[count - 1].offsetWidth <= rail.clientWidth + 1;
      controls.hidden = fits;
      if (fits) {
        while (rail.childElementCount > count) rail.lastElementChild.remove();
      } else if (rail.childElementCount === count) {
        for (const card of Array.from(rail.children).slice(0, 6)) {
          const copy = card.cloneNode(true);
          copy.setAttribute("aria-hidden", "true");
          copy.tabIndex = -1;
          rail.append(copy);
        }
      }
    });
    this.observer.observe(rail);
    const wrap = () => {
      if (loop() && rail.scrollLeft >= loop() - 1) {
        rail.scrollLeft = Math.max(0, rail.scrollLeft - loop());
      }
    };
    rail.addEventListener("scroll", () => {
      clearTimeout(this.settle);
      this.settle = setTimeout(wrap, 120);
    }, { signal, passive: true });
    function advance(direction) {
      if (controls.hidden || !step()) return;
      wrap();
      if (direction < 0 && rail.scrollLeft < 1) rail.scrollLeft = loop();
      rail.scrollBy({ left: step() * direction, behavior: motion.matches ? "instant" : "smooth" });
    }
    for (const button of controls.querySelectorAll("[data-step]")) {
      button.addEventListener("click", () => advance(Number(button.dataset.step)), { signal });
    }
    this.timer = setInterval(() => {
      if (paused || document.hidden || rail.matches(":focus-within, :active") ||
          (matchMedia("(hover: hover)").matches && this.matches(":hover"))) return;
      const bounds = rail.getBoundingClientRect();
      if (bounds.bottom > 0 && bounds.top < innerHeight) advance(1);
    }, this.classList.contains("on-air") ? 5200 : 6600);
  }
});
