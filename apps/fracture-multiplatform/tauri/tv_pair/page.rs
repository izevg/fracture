use std::fmt::Write;

use super::TvPairingMode;

pub(super) fn render(mode: TvPairingMode, token: Option<&str>) -> String {
    let (title, description, label, placeholder, kind) = match mode {
        TvPairingMode::Subscription => (
            "Подписка Fracture",
            "Вставьте HTTPS-ссылку на подписку, строку vless:// или конфигурацию в Base64.",
            "Подписка или конфигурация",
            "https://…",
            "body",
        ),
        TvPairingMode::VkAuth => (
            "Передача токена сигнального канала",
            "Скопируйте адрес страницы после авторизации или токен из этого адреса и вставьте его ниже.",
            "Адрес перенаправления или токен",
            "Вставьте сюда",
            "vk_token",
        ),
    };
    let mut html = String::from(HEAD);
    write!(
        html,
        r#"<title>{title}</title></head><body><main><h1>{title}</h1><p>{description}</p>
<form id="pair" data-kind="{kind}">
<label for="value">{label}</label>
<textarea id="value" required rows="5" placeholder="{placeholder}" autocomplete="off"
autocapitalize="off" spellcheck="false"></textarea>"#
    )
    .expect("write to String");
    if let Some(token) = token {
        // The token comes from the server-generated hex string after authentication.
        write!(html, r#"<input id="token" type="hidden" value="{token}">"#)
            .expect("write to String");
    } else {
        html.push_str(r#"<label for="code">Код на телевизоре</label>
<input id="code" required inputmode="numeric" autocomplete="off" maxlength="7" placeholder="000-000">"#);
    }
    html.push_str(TAIL);
    html
}

const HEAD: &str = r#"<!doctype html><html lang="ru"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
:root{color-scheme:dark;font:16px system-ui,sans-serif;background:#131315;color:#f5f5f5}
*{box-sizing:border-box}body{margin:0;padding:clamp(1rem,5vw,3rem)}
main{max-width:32rem;margin:5vh auto;padding:clamp(1rem,5vw,2rem);background:#1d1d20;border:1px solid #3d3d42;border-radius:1rem}
h1{margin:0;font-size:1.6rem}p{color:#c5c5ca;line-height:1.5}
label{display:block;margin:1.2rem 0 .5rem}textarea,input,button{font:inherit;width:100%;min-height:44px;border-radius:.5rem;padding:.75rem}
textarea,input{background:#131315;color:inherit;border:1px solid #65656d}textarea{resize:vertical}
button{margin-top:1.25rem;background:#b7f700;color:#131315;font-weight:700;border:0;cursor:pointer}
button:disabled{opacity:.65;cursor:default}:focus-visible{outline:2px solid #b7f700;outline-offset:3px}
#status:empty{display:none}
</style>"#;

const TAIL: &str = r#"<button type="submit">Отправить на телевизор</button>
<p id="status" role="status"></p></form></main>
<script>
const form = document.getElementById('pair');
const status = document.getElementById('status');
const button = form.querySelector('button');
const valueInput = document.getElementById('value');
const codeInput = document.getElementById('code');
form.addEventListener('submit', async (event) => {
  event.preventDefault();
  const value = valueInput.value.trim();
  if (!value) { status.textContent = 'Введите данные для отправки.'; return; }
  const payload_kind = form.dataset.kind === 'body' && value.startsWith('https://')
    ? 'url' : form.dataset.kind;
  const body = { payload_kind, value };
  if (codeInput) {
    const digits = codeInput.value.replace(/\D/g, '');
    if (digits.length !== 6) { status.textContent = 'Введите шестизначный код.'; return; }
    body.pairing_code = digits.slice(0, 3) + '-' + digits.slice(3);
  } else {
    body.token = document.getElementById('token').value;
  }
  button.disabled = true;
  status.textContent = 'Отправка…';
  try {
    const response = await fetch('/api/submit', {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body)
    });
    if (response.ok && (await response.json()).ok) {
      valueInput.value = '';
      status.textContent = 'Отправлено. Продолжите на телевизоре.';
      return;
    }
    status.textContent = response.status === 403 ? 'Проверьте код или отсканируйте новый QR-код.'
      : response.status === 429 ? 'Слишком много попыток. Отсканируйте QR-код или начните новый сеанс.'
      : response.status === 413 ? 'Размер данных превышает 4 МБ.' : 'Не удалось принять данные.';
  } catch {
    status.textContent = 'Телевизор недоступен. Проверьте Wi-Fi и откройте новый сеанс.';
  }
  button.disabled = false;
});
</script></body></html>"#;
