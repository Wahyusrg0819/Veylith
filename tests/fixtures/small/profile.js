function showConfirmation(message) {
  document.getElementById("confirmation").textContent = message;
}
function onSave() {
  showConfirmation("Profil tersimpan.");
}
document.getElementById("save").addEventListener("click", onSave);
