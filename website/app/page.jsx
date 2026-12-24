import LandingPage from "../components/LandingPage";
import { latestMacDmg } from "../scripts/webvm-release.mjs";

export const dynamic = "force-static";
export const revalidate = 3600;

export default async function Page() {
  const dmg = await latestMacDmg().catch((error) => {
    console.warn("Could not load macOS release:", error.message);
    return null;
  });
  return <LandingPage dmg={dmg} />;
}
