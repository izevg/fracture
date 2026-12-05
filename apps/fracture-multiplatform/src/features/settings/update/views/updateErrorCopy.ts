import type { DesktopUpdateError } from "@/types";

export const updateErrorMessages = {
  busy: "Другая операция обновления ещё выполняется.",
  preferences: "Не удалось сохранить настройки обновления.",
  network: "Не удалось получить релиз с GitHub. Попробуйте ещё раз.",
  invalid_release: "В релизе GitHub указаны некорректные данные.",
  invalid_signature: "Подпись списка файлов релиза не прошла проверку.",
  invalid_asset: "Файл обновления не прошёл проверку.",
  release_changed: "Версия или способ установки изменились. Проверьте обновления ещё раз.",
  disconnect_first: "Пакет проверен. Отключите Fracture, оставив его сервис запущенным, и повторите установку.",
  disconnect_failed: "Не удалось отключить Fracture. Отключите соединение и повторите установку.",
  permission_required: "Проверьте права записи в папку установки и разрешение на запуск Fracture, затем повторите установку.",
  service_update_required: "Сначала установите системный сервис этой версии из DEB или RPM, затем обновите AppImage.",
  install_failed: "Не удалось установить обновление. Проверьте разрешения и попробуйте ещё раз.",
} satisfies Record<DesktopUpdateError, string>;

export function isUpdateError(error: unknown): error is DesktopUpdateError {
  return typeof error === "string" && Object.hasOwn(updateErrorMessages, error);
}

export function updateErrorCopy(error: unknown, isAndroid: boolean): string {
  if (error === "permission_required" && isAndroid) {
    return "Разрешите Fracture устанавливать приложения из этого источника в настройках Android, затем повторите установку.";
  }
  return isUpdateError(error) ? updateErrorMessages[error] : updateErrorMessages.install_failed;
}
