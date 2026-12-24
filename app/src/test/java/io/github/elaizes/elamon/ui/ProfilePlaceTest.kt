package io.github.elaizes.elamon.ui

import io.github.elaizes.elamon.Guarded
import io.github.elaizes.elamon.data.Profile
import io.github.elaizes.elamon.data.ProfileSource
import io.github.elaizes.elamon.data.ServiceInfo
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.UnlockProfile
import kotlin.test.Test
import kotlin.test.assertEquals

/** Where Settings says a phone's profile is set on the computer. */
class ProfilePlaceTest {
	private fun at(file: String, line: Int) = Profile(id = "pixel-9", source = ProfileSource(file, line))

	@Test
	fun anAdminIsToldTheFileAndLine() {
		assertEquals(ProfilePlace.InFolder("elamond.d/phones.toml", 4), profilePlace(at("elamond.d/phones.toml", 4)))
		assertEquals(ProfilePlace.InFolder("elamond.toml", 61), profilePlace(at("elamond.toml", 61)))
		// Outside the settings folder: by its path.
		assertEquals(ProfilePlace.AtPath("/etc/elamon/desk.toml", 3), profilePlace(at("/etc/elamon/desk.toml", 3)))
		// Written by Nix: set there, not in the file.
		assertEquals(ProfilePlace.Nix("pixel-9"), profilePlace(at("/nix/store/0000000000000000000000000000000-elamond.toml", 61)))
		// Nothing in it reads as something else.
		assertEquals(ProfilePlace.InFolder("elamond.d/phones.toml", 4), profilePlace(at("elamond.d/‮phones.toml", 4)))
	}

	@Test
	fun whatThePhoneIsUnlockedForIsNamedAsItMatters() {
		// The strongest first, whatever the settings' order; one a newer service has is left out.
		assertEquals(listOf(Guarded.Power, Guarded.Units, Guarded.Media), unlockKinds(UnlockProfile(listOf("media", "units", "teleport", "power"))))
		assertEquals(emptyList(), unlockKinds(UnlockProfile(emptyList())))
	}

	@Test
	fun theEditorIsOpenedWhereTheComputerOffersIt() {
		val service = ServiceInfo(id = "a", name = "Desk", version = "1.0.0")
		fun ui(vararg features: String) = UiDoc(version = "1", service = service.copy(features = features.toList()))
		assertEquals(true, offersEditor(ui("admin", "editor")))
		assertEquals(false, offersEditor(ui("admin")))
		// Its ui not kept yet.
		assertEquals(false, offersEditor(null))
	}

	@Test
	fun otherRolesAreToldTheTable() {
		assertEquals(ProfilePlace.Table("pixel-9"), profilePlace(Profile(id = "pixel-9")))
		assertEquals(ProfilePlace.Table("default"), profilePlace(Profile()))
	}
}
