// Injecte dans chaque fenetre Tauri : fournit window.pi (meme interface que le preload Electron).
(() => {
  const T = () => window.__TAURI__, inv = (c, a) => T().core.invoke(c, a);
  const isWidget = location.pathname.endsWith('widget.html');
  const subs = [], go = [];
  let hooked = false;
  const hook = () => {
    if (hooked) return; hooked = true;
    T().event.listen('state', e => { opacity(e.payload); subs.forEach(f => f(e.payload)); });
    T().event.listen('go', e => go.forEach(f => f(e.payload)));
  };
  // Pas d'opacite de fenetre dans Tauri : on l'applique au document du widget.
  const opacity = s => { if (isWidget && s && s.settings) document.documentElement.style.opacity = s.settings.widgets.opacity; };
  window.pi = {
    state: () => inv('state').then(s => (opacity(s), s)),
    onState: f => { hook(); subs.push(f); },
    onGo: f => { hook(); go.push(f); },
    set: patch => inv('set', { patch }),
    widget: (action, kind) => inv('widget', { action, kind }),
    openMain: view => inv('open_main', { view: view || null }),
    clearLog: () => inv('clear_log'),
    testNotif: () => inv('test_notif'),
    refresh: () => inv('refresh'),
    menu: kind => inv('menu', { kind })
  };
  document.addEventListener('DOMContentLoaded', () => document.documentElement.classList.add('tauri'));
  // -webkit-app-region n'existe pas ici : on deplace le widget au premier mouvement apres un clic
  // (et pas au clic, pour garder le double-clic qui ouvre l'appli).
  if (isWidget) addEventListener('mousedown', e => {
    if (e.button || e.target.closest('#x,#wsp,button,input,a')) return;
    const move = () => { off(); T().window.getCurrentWindow().startDragging(); };
    const off = () => { removeEventListener('mousemove', move); removeEventListener('mouseup', off); };
    addEventListener('mousemove', move); addEventListener('mouseup', off);
  });
})();
